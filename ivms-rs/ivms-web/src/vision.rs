//! Detección de personas con YOLOX-Nano (Apache-2.0) sobre ONNX Runtime.
//!
//! El motor corre en un hilo propio, independiente de las peticiones HTTP.
//! Cada ciclo pide una captura ISAPI a cada cámara con vídeo (en paralelo),
//! la pasa por la red y publica cajas normalizadas para que el navegador las
//! dibuje sobre la miniatura. La prueba se considera superada cuando el
//! número de cámaras distintas que han detectado al menos una persona llega
//! a la meta configurada (3 por defecto).

use crate::telegram::{self, Photo};
use crate::Nvr;
use chrono::{Datelike, Local, Timelike};
use ivms_core::IsapiClient;
use ort::session::Session;
use ort::value::Tensor;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const INPUT: usize = 416;
const NUM_CLASSES: usize = 80;
const CHANNELS: usize = 5 + NUM_CLASSES;
const ANCHORS: usize = 3549;
const PAD: f32 = 114.0;
/// Confianza mínima por defecto (40 %). Se puede ajustar desde `/vision`.
const DEFAULT_MIN_CONFIDENCE: f32 = 0.40;
/// Límites del ajuste de confianza mínima.
const MIN_CONFIDENCE_MIN: f32 = 0.30;
const MIN_CONFIDENCE_MAX: f32 = 0.90;
const NMS_IOU: f32 = 0.45;
/// Una cámara cuenta como "detectando ahora" si su última captura es reciente.
const ACTIVE_FRESH_MS: u64 = 5000;
/// Ventana para agrupar en un mismo aviso las cámaras que detectan a la vez.
const EVENT_BURST_MS: u64 = 3500;
/// Si una cámara deja de ver personas más de esto, la siguiente detección
/// cuenta como un episodio nuevo (y puede generar otro aviso).
const EPISODE_GAP_MS: u64 = 8000;
/// Cada cuánto revisa el hilo programador si toca iniciar o parar.
const SCHEDULE_TICK_MS: u64 = 2000;

#[derive(Clone)]
struct ScheduleCfg {
    enabled: bool,
    start_min: u16,
    end_min: u16,
    /// Índice 0 = lunes … 6 = domingo.
    days: [bool; 7],
}

impl Default for ScheduleCfg {
    fn default() -> Self {
        Self {
            enabled: false,
            start_min: 8 * 60,
            end_min: 18 * 60,
            days: [true; 7],
        }
    }
}

#[derive(Clone)]
struct TelegramCfg {
    enabled: bool,
    chat_id: String,
    cooldown_secs: u64,
}

impl Default for TelegramCfg {
    fn default() -> Self {
        Self {
            enabled: false,
            chat_id: String::new(),
            cooldown_secs: 60,
        }
    }
}

#[derive(Clone)]
struct VisionConfig {
    schedule: ScheduleCfg,
    telegram: TelegramCfg,
    /// Confianza mínima (0..1) para aceptar una persona.
    min_confidence: f32,
}

impl Default for VisionConfig {
    fn default() -> Self {
        Self {
            schedule: ScheduleCfg::default(),
            telegram: TelegramCfg::default(),
            min_confidence: DEFAULT_MIN_CONFIDENCE,
        }
    }
}

#[derive(Default)]
struct NotifyState {
    last_attempt_ms: Option<u64>,
    last_ok_ms: Option<u64>,
    last_error: Option<String>,
}

struct PendingShot {
    id: String,
    name: String,
    boxes: Vec<NormBox>,
    confidence: f32,
    bytes: Vec<u8>,
    at_ms: u64,
}

#[derive(Clone)]
struct Attempt {
    label: String,
    client: Arc<IsapiClient>,
    stream_id: u32,
}

#[derive(Clone, Copy)]
struct NormBox {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    score: f32,
}

struct Cam {
    id: String,
    name: String,
    kind: String,
    attempts: Vec<Attempt>,
    source: Option<String>,
    width: u32,
    height: u32,
    last_update_ms: Option<u64>,
    last_detect_ms: Option<u64>,
    first_seen_ms: Option<u64>,
    seen_in_test: bool,
    count: u32,
    confidence: f32,
    boxes: Vec<NormBox>,
    frames: u64,
    hits: u64,
    latency_ms: f64,
    fetch_ms: f64,
    image: Vec<u8>,
    version: u64,
    error: Option<String>,
}

struct Inner {
    running: bool,
    /// true si la prueba la arrancó el programador horario.
    auto_started: bool,
    required: usize,
    started_ms: Option<u64>,
    stopped_ms: Option<u64>,
    success_ms: Option<u64>,
    model_loaded: bool,
    model_error: Option<String>,
    error: Option<String>,
    cycles: u64,
    cycle_ms: Option<f64>,
    cameras: Vec<Cam>,
}

/// Estado compartido del motor de visión.
pub struct Vision {
    inner: Mutex<Inner>,
    /// Cambia cada vez que se inicia o detiene una prueba. Un hilo antiguo
    /// compara su generación antes de escribir y se retira si ya no es el suyo.
    generation: AtomicU64,
    /// Configuración persistente (horario y Telegram) en `vision.json`.
    config_path: PathBuf,
    config: Mutex<VisionConfig>,
    /// Token del bot, aparte y cifrado con DPAPI en Windows.
    token_path: PathBuf,
    token: Mutex<Option<String>>,
    notify: Mutex<NotifyState>,
}

impl Vision {
    /// `dir` es la carpeta de datos de ivms-web (junto a `config.json`);
    /// allí se guardan `vision.json`, `telegram.token` y los avisos.
    pub fn new(dir: PathBuf) -> Self {
        let config_path = dir.join("vision.json");
        let token_path = dir.join("telegram.token");
        let config = load_vision_config(&config_path);
        let token = crate::cred::load(&token_path)
            .map(|t| t.trim().to_string())
            .filter(|t| !t.is_empty());
        Self {
            inner: Mutex::new(Inner {
                running: false,
                auto_started: false,
                required: 3,
                started_ms: None,
                stopped_ms: None,
                success_ms: None,
                model_loaded: false,
                model_error: None,
                error: None,
                cycles: 0,
                cycle_ms: None,
                cameras: Vec::new(),
            }),
            generation: AtomicU64::new(0),
            config_path,
            config: Mutex::new(config),
            token_path,
            token: Mutex::new(token),
            notify: Mutex::new(NotifyState::default()),
        }
    }

    /// Descubre las cámaras con vídeo, reinicia la prueba y lanza el hilo.
    pub fn start(self: &Arc<Self>, nvr: Nvr, required: usize) -> Result<(), String> {
        self.start_with(nvr, required, false)
    }

    fn start_with(
        self: &Arc<Self>,
        nvr: Nvr,
        required: usize,
        auto_started: bool,
    ) -> Result<(), String> {
        let t_discover = Instant::now();
        let cameras = match discover_cameras(&nvr) {
            Ok(c) => c,
            Err(e) => {
                self.fail_start(&e);
                return Err(e);
            }
        };
        if cameras.is_empty() {
            let e = "no hay cámaras con vídeo disponibles para la prueba".to_string();
            self.fail_start(&e);
            return Err(e);
        }

        let total = cameras.len();
        let required = required.clamp(1, total);
        let gen = self.generation.fetch_add(1, Ordering::SeqCst).wrapping_add(1);
        {
            let mut inner = self.inner.lock().unwrap();
            *inner = Inner {
                running: true,
                auto_started,
                required,
                started_ms: Some(now_ms()),
                stopped_ms: None,
                success_ms: None,
                model_loaded: false,
                model_error: None,
                error: None,
                cycles: 0,
                cycle_ms: None,
                cameras,
            };
        }
        crate::log_line(&format!(
            "visión: {} iniciada · {} cámaras con vídeo · meta {} · descubiertas en {:.0} ms",
            if auto_started { "monitorización automática" } else { "prueba" },
            total,
            required,
            t_discover.elapsed().as_secs_f64() * 1000.0
        ));

        let engine = Arc::clone(self);
        let spawned = thread::Builder::new()
            .name("ivms-vision".into())
            .spawn(move || worker(engine, gen));
        if let Err(e) = spawned {
            let msg = format!("no se pudo crear el hilo de visión: {e}");
            let mut inner = self.inner.lock().unwrap();
            inner.running = false;
            inner.error = Some(msg.clone());
            inner.model_error = Some(msg.clone());
            return Err(msg);
        }
        Ok(())
    }

    fn fail_start(&self, msg: &str) {
        self.generation.fetch_add(1, Ordering::SeqCst);
        let mut inner = self.inner.lock().unwrap();
        inner.running = false;
        inner.auto_started = false;
        inner.stopped_ms = inner.started_ms.map(|_| now_ms());
        inner.error = Some(msg.to_string());
        inner.model_error = None;
    }

    /// Detiene la prueba. Se conserva el progreso y la última imagen.
    pub fn stop(&self) {
        let was_running = {
            let mut inner = self.inner.lock().unwrap();
            let was = inner.running;
            inner.running = false;
            inner.auto_started = false;
            inner.stopped_ms = Some(now_ms());
            was
        };
        self.generation.fetch_add(1, Ordering::SeqCst);
        if was_running {
            crate::log_line("visión: prueba detenida");
        }
    }

    /// Configuración visible para `/vision` (nunca incluye el token).
    pub fn config_json(&self) -> Value {
        let (schedule, telegram, detection) = self.config_snapshot();
        json!({
            "ok": true,
            "schedule": schedule,
            "telegram": telegram,
            "detection": detection,
        })
    }

    fn config_snapshot(&self) -> (Value, Value, Value) {
        let cfg = self
            .config
            .lock()
            .map(|c| c.clone())
            .unwrap_or_default();
        let token_set = self
            .token
            .lock()
            .map(|t| t.as_ref().map(|s| !s.trim().is_empty()).unwrap_or(false))
            .unwrap_or(false);
        let notify = self.notify.lock().unwrap();
        (
            schedule_json(&cfg.schedule),
            telegram_json(&cfg.telegram, token_set, &notify),
            detection_json(cfg.min_confidence),
        )
    }

    /// Guarda el horario y lo aplica en el siguiente tic del programador.
    pub fn set_schedule(
        &self,
        enabled: bool,
        start: &str,
        end: &str,
        days: [bool; 7],
    ) -> Result<Value, String> {
        let start_min =
            parse_hhmm(start).ok_or_else(|| "hora de inicio no válida (usa HH:MM)".to_string())?;
        let end_min =
            parse_hhmm(end).ok_or_else(|| "hora de fin no válida (usa HH:MM)".to_string())?;
        if enabled && !days.iter().any(|d| *d) {
            return Err("selecciona al menos un día para el horario".into());
        }
        let mut cfg = self.config.lock().unwrap().clone();
        cfg.schedule = ScheduleCfg {
            enabled,
            start_min,
            end_min,
            days,
        };
        save_vision_config(&self.config_path, &cfg)?;
        *self.config.lock().unwrap() = cfg.clone();
        let active_days: Vec<&str> = ["L", "M", "X", "J", "V", "S", "D"]
            .into_iter()
            .enumerate()
            .filter(|(i, _)| cfg.schedule.days[*i])
            .map(|(_, d)| d)
            .collect();
        crate::log_line(&format!(
            "visión: horario {} · {}–{} · días {}",
            if enabled { "activado" } else { "desactivado" },
            fmt_hhmm(start_min),
            fmt_hhmm(end_min),
            if active_days.is_empty() {
                "ninguno".to_string()
            } else {
                active_days.join(" ")
            }
        ));
        Ok(self.config_json())
    }

    /// Ajusta la confianza mínima para aceptar una detección de persona.
    pub fn set_detection(&self, min_confidence: f32) -> Result<Value, String> {
        if !min_confidence.is_finite()
            || !(MIN_CONFIDENCE_MIN..=MIN_CONFIDENCE_MAX).contains(&min_confidence)
        {
            return Err(format!(
                "la confianza mínima debe estar entre {} % y {} %",
                (MIN_CONFIDENCE_MIN * 100.0).round() as u32,
                (MIN_CONFIDENCE_MAX * 100.0).round() as u32
            ));
        }
        let mut cfg = self.config.lock().unwrap().clone();
        cfg.min_confidence = min_confidence;
        save_vision_config(&self.config_path, &cfg)?;
        *self.config.lock().unwrap() = cfg;
        crate::log_line(&format!(
            "visión: confianza mínima {:.0} %",
            min_confidence * 100.0
        ));
        Ok(self.config_json())
    }

    /// Guarda los ajustes de Telegram. Un token vacío conserva el actual;
    /// `clear_token` lo borra del almacén cifrado.
    pub fn set_telegram(
        &self,
        enabled: bool,
        chat_id: &str,
        cooldown_secs: u64,
        token: Option<String>,
        clear_token: bool,
    ) -> Result<Value, String> {
        let chat_id = chat_id.trim().to_string();
        let cooldown_secs = cooldown_secs.clamp(5, 3600);
        let new_token = token
            .map(|t| t.trim().to_string())
            .filter(|t| !t.is_empty());
        let current_token = self.token.lock().unwrap().clone();
        let effective = if let Some(t) = new_token.as_ref() {
            Some(t.clone())
        } else if clear_token {
            None
        } else {
            current_token.clone()
        };
        if enabled && effective.is_none() {
            return Err("para activar Telegram indica primero el token del bot".into());
        }
        if enabled && chat_id.is_empty() {
            return Err("para activar Telegram indica el chat ID de destino".into());
        }

        if let Some(t) = new_token.as_ref() {
            crate::cred::save(&self.token_path, t)
                .map_err(|e| format!("no se pudo guardar el token de Telegram: {e}"))?;
        } else if clear_token {
            let _ = fs::remove_file(&self.token_path);
        }

        let mut cfg = self.config.lock().unwrap().clone();
        cfg.telegram = TelegramCfg {
            enabled,
            chat_id,
            cooldown_secs,
        };
        save_vision_config(&self.config_path, &cfg)?;
        *self.config.lock().unwrap() = cfg;
        *self.token.lock().unwrap() = effective;
        crate::log_line(&format!(
            "visión: avisos Telegram {} · enfriamiento {} s",
            if enabled { "activados" } else { "desactivados" },
            cooldown_secs
        ));
        Ok(self.config_json())
    }

    /// Envía un mensaje de prueba con una imagen por el mismo camino real.
    pub fn telegram_test(&self) -> Result<Value, String> {        let cfg = self.config.lock().unwrap().telegram.clone();
        let token = self
            .token
            .lock()
            .unwrap()
            .clone()
            .filter(|t| !t.trim().is_empty())
            .ok_or_else(|| "guarda primero el token del bot de Telegram".to_string())?;
        if cfg.chat_id.trim().is_empty() {
            return Err("indica el chat ID de Telegram".into());
        }
        let now = now_ms();
        {
            let mut n = self.notify.lock().unwrap();
            n.last_attempt_ms = Some(now);
            n.last_error = None;
        }
        match telegram::send_test(&token, &cfg.chat_id) {
            Ok(()) => {
                let mut n = self.notify.lock().unwrap();
                n.last_ok_ms = Some(now_ms());
                n.last_error = None;
                drop(n);
                crate::log_line("visión: aviso de prueba de Telegram enviado");
                Ok(json!({ "ok": true }))
            }
            Err(e) => {
                self.notify.lock().unwrap().last_error = Some(e.clone());
                crate::log_line(&format!("visión: fallo en la prueba de Telegram: {e}"));
                Err(e)
            }
        }
    }

    /// Envía a Telegram las capturas actuales de las cámaras que están
    /// detectando personas, anotadas igual que un aviso real, para previsualizar
    /// cómo llegan las imágenes sin esperar a una ráfaga.
    pub fn telegram_preview(&self) -> Result<Value, String> {
        let cfg = self.config.lock().unwrap().telegram.clone();
        let token = self
            .token
            .lock()
            .unwrap()
            .clone()
            .filter(|t| !t.trim().is_empty())
            .ok_or_else(|| "guarda primero el token del bot de Telegram".to_string())?;
        if cfg.chat_id.trim().is_empty() {
            return Err("indica el chat ID de Telegram".into());
        }
        let shots: Vec<PendingShot> = {
            let inner = self.inner.lock().unwrap();
            inner
                .cameras
                .iter()
                .filter(|c| c.count > 0 && !c.image.is_empty())
                .take(10)
                .map(|c| PendingShot {
                    id: c.id.clone(),
                    name: c.name.clone(),
                    boxes: c.boxes.clone(),
                    confidence: c.confidence,
                    bytes: c.image.clone(),
                    at_ms: c.last_update_ms.unwrap_or_else(now_ms),
                })
                .collect()
        };
        if shots.is_empty() {
            return Err(
                "no hay personas detectadas ahora mismo: inicia la prueba y espera a que \
                 alguna cámara detecte, o baja la confianza mínima"
                    .into(),
            );
        }
        let n_shots = shots.len();
        let now = now_ms();
        {
            let mut n = self.notify.lock().unwrap();
            n.last_attempt_ms = Some(now);
            n.last_error = None;
        }
        match telegram::send_photos(&token, &cfg.chat_id, &build_alert_photos(shots, true)) {
            Ok(n) => {
                let mut st = self.notify.lock().unwrap();
                st.last_ok_ms = Some(now_ms());
                st.last_error = None;
                drop(st);
                crate::log_line(&format!(
                    "visión: previsualización de aviso enviada a Telegram ({n} cámara(s))"
                ));
                Ok(json!({ "ok": true, "cameras": n_shots, "photos": n }))
            }
            Err(e) => {
                self.notify.lock().unwrap().last_error = Some(e.clone());
                crate::log_line(&format!(
                    "visión: fallo al enviar la previsualización a Telegram: {e}"
                ));
                Err(e)
            }
        }
    }

    /// Devuelve token, chat y enfriamiento solo si los avisos están listos.
    fn telegram_ready(&self) -> Option<(String, String, u64)> {
        let cfg = self.config.lock().ok()?.telegram.clone();
        if !cfg.enabled {
            return None;
        }
        let chat_id = cfg.chat_id.trim().to_string();
        if chat_id.is_empty() {
            return None;
        }
        let token = self.token.lock().ok()?.clone()?;
        if token.trim().is_empty() {
            return None;
        }
        Some((token, chat_id, cfg.cooldown_secs.max(5)))
    }

    fn note_alert_attempt(&self, now: u64) {
        let mut n = self.notify.lock().unwrap();
        n.last_attempt_ms = Some(now);
        n.last_error = None;
    }

    fn note_alert_ok(&self, now: u64) {
        let mut n = self.notify.lock().unwrap();
        n.last_ok_ms = Some(now);
        n.last_error = None;
    }

    fn note_alert_err(&self, error: &str) {
        self.notify.lock().unwrap().last_error = Some(error.to_string());
    }

    /// Última captura JPEG recibida de una cámara.
    pub fn image(&self, id: &str) -> Option<Vec<u8>> {
        let inner = self.inner.lock().unwrap();
        inner
            .cameras
            .iter()
            .find(|c| c.id == id)
            .filter(|c| !c.image.is_empty())
            .map(|c| c.image.clone())
    }

    /// Estado completo que consume `/vision` mediante `/api/vision/state`.
    pub fn status(&self) -> Value {
        let (schedule, telegram, detection) = self.config_snapshot();
        let now = now_ms();
        let mut inner = self.inner.lock().unwrap();
        maybe_mark_success(&mut inner, now);

        let seen_count = inner.cameras.iter().filter(|c| c.seen_in_test).count();
        let mut active_count = 0usize;
        let mut people_now = 0usize;
        let cameras: Vec<Value> = inner
            .cameras
            .iter()
            .map(|c| {
                let fresh = c
                    .last_update_ms
                    .map(|t| now.saturating_sub(t) <= ACTIVE_FRESH_MS)
                    .unwrap_or(false);
                let active = inner.running && fresh && c.count > 0;
                if active {
                    active_count += 1;
                    people_now += c.count as usize;
                }
                let boxes: Vec<Value> = c
                    .boxes
                    .iter()
                    .map(|b| {
                        json!({
                            "x": b.x,
                            "y": b.y,
                            "w": b.w,
                            "h": b.h,
                            "score": b.score,
                        })
                    })
                    .collect();
                json!({
                    "id": c.id,
                    "name": c.name,
                    "kind": c.kind,
                    "source": c.source,
                    "width": c.width,
                    "height": c.height,
                    "fresh": fresh,
                    "detected": active,
                    "count": if fresh { c.count } else { 0 },
                    "confidence": if fresh { c.confidence } else { 0.0 },
                    "boxes": boxes,
                    "seenInTest": c.seen_in_test,
                    "firstSeenMs": c.first_seen_ms,
                    "lastDetectMs": c.last_detect_ms,
                    "lastUpdateMs": c.last_update_ms,
                    "frames": c.frames,
                    "hits": c.hits,
                    "latencyMs": c.latency_ms,
                    "fetchMs": c.fetch_ms,
                    "version": c.version,
                    "hasImage": !c.image.is_empty(),
                    "error": c.error,
                })
            })
            .collect();

        let elapsed_ms = match (inner.running, inner.started_ms) {
            (true, Some(start)) => now.saturating_sub(start),
            (false, Some(start)) => inner
                .stopped_ms
                .unwrap_or(now)
                .saturating_sub(start),
            _ => 0,
        };

        json!({
            "ok": true,
            "running": inner.running,
            "autoStarted": inner.auto_started,
            "required": inner.required,
            "totalCameras": inner.cameras.len(),
            "seenCount": seen_count,
            "activeCount": active_count,
            "peopleNow": people_now,
            "success": inner.success_ms.is_some(),
            "successMs": inner.success_ms,
            "startedMs": inner.started_ms,
            "elapsedMs": elapsed_ms,
            "cycles": inner.cycles,
            "cycleMs": inner.cycle_ms,
            "nowMs": now,
            "model": {
                "loaded": inner.model_loaded,
                "label": "YOLOX-Nano · ONNX Runtime",
                "error": inner.model_error,
            },
            "schedule": schedule,
            "telegram": telegram,
            "detection": detection,
            "error": inner.error,
            "cameras": cameras,
        })
    }
}

// ---------------------------------------------------------------------------
// Configuración persistente, horario y avisos
// ---------------------------------------------------------------------------

fn load_vision_config(path: &Path) -> VisionConfig {
    let mut cfg = VisionConfig::default();
    let Ok(text) = fs::read_to_string(path) else {
        return cfg;
    };
    let Ok(v) = serde_json::from_str::<Value>(&text) else {
        crate::log_line(&format!(
            "visión: aviso: {} no es JSON válido; se usan valores por defecto",
            path.display()
        ));
        return cfg;
    };
    if let Some(s) = v.get("schedule") {
        if let Some(b) = s.get("enabled").and_then(Value::as_bool) {
            cfg.schedule.enabled = b;
        }
        if let Some(start) = s.get("start").and_then(Value::as_str) {
            if let Some(m) = parse_hhmm(start) {
                cfg.schedule.start_min = m;
            }
        }
        if let Some(end) = s.get("end").and_then(Value::as_str) {
            if let Some(m) = parse_hhmm(end) {
                cfg.schedule.end_min = m;
            }
        }
        if let Some(days) = s.get("days").and_then(Value::as_array) {
            for (i, day) in days.iter().take(7).enumerate() {
                if let Some(b) = day.as_bool() {
                    cfg.schedule.days[i] = b;
                }
            }
        }
    }
    if let Some(t) = v.get("telegram") {
        if let Some(b) = t.get("enabled").and_then(Value::as_bool) {
            cfg.telegram.enabled = b;
        }
        if let Some(chat) = t.get("chatId").and_then(Value::as_str) {
            cfg.telegram.chat_id = chat.trim().to_string();
        }
        if let Some(secs) = t
            .get("cooldownSecs")
            .and_then(Value::as_u64)
            .map(|n| n.clamp(5, 3600))
        {
            cfg.telegram.cooldown_secs = secs;
        }
    }
    if let Some(conf) = v.get("minConfidence").and_then(Value::as_f64) {
        let conf = conf as f32;
        if conf.is_finite() {
            cfg.min_confidence = conf.clamp(MIN_CONFIDENCE_MIN, MIN_CONFIDENCE_MAX);
        }
    }
    cfg
}

fn save_vision_config(path: &Path, cfg: &VisionConfig) -> Result<(), String> {
    if let Some(dir) = path.parent() {
        if !dir.as_os_str().is_empty() {
            fs::create_dir_all(dir).map_err(|e| {
                format!("no se pudo crear {}: {e}", dir.display())
            })?;
        }
    }
    let data = json!({
        "version": 1,
        "minConfidence": cfg.min_confidence,
        "schedule": {
            "enabled": cfg.schedule.enabled,
            "start": fmt_hhmm(cfg.schedule.start_min),
            "end": fmt_hhmm(cfg.schedule.end_min),
            "days": cfg.schedule.days,
        },
        "telegram": {
            "enabled": cfg.telegram.enabled,
            "chatId": cfg.telegram.chat_id,
            "cooldownSecs": cfg.telegram.cooldown_secs,
        },
    })
    .to_string();
    write_private(path, data.as_bytes())
        .map_err(|e| format!("no se pudo guardar {}: {e}", path.display()))
}

fn write_private(path: &Path, data: &[u8]) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let mut f = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(path)?;
        f.write_all(data)?;
        f.sync_all()?;
    }
    #[cfg(not(unix))]
    {
        fs::write(path, data)?;
    }
    Ok(())
}

fn parse_hhmm(text: &str) -> Option<u16> {
    let (h, m) = text.trim().split_once(':')?;
    let h: u32 = h.trim().parse().ok()?;
    let m: u32 = m.trim().parse().ok()?;
    if h > 23 || m > 59 {
        return None;
    }
    Some((h * 60 + m) as u16)
}

fn fmt_hhmm(minutes: u16) -> String {
    format!("{:02}:{:02}", minutes / 60, minutes % 60)
}

fn schedule_in_window(cfg: &ScheduleCfg, weekday: usize, minutes: u16) -> bool {
    if !cfg.enabled || !cfg.days.get(weekday).copied().unwrap_or(false) {
        return false;
    }
    let (start, end) = (cfg.start_min, cfg.end_min);
    if start == end {
        true
    } else if start < end {
        minutes >= start && minutes < end
    } else {
        minutes >= start || minutes < end
    }
}

fn current_schedule_info(cfg: &ScheduleCfg) -> (bool, usize, u16) {
    let now = Local::now();
    let weekday = now.weekday().num_days_from_monday() as usize;
    let minutes = (now.hour() * 60 + now.minute()) as u16;
    (schedule_in_window(cfg, weekday, minutes), weekday, minutes)
}

fn schedule_json(cfg: &ScheduleCfg) -> Value {
    let (in_window, weekday, minutes) = current_schedule_info(cfg);
    json!({
        "enabled": cfg.enabled,
        "start": fmt_hhmm(cfg.start_min),
        "end": fmt_hhmm(cfg.end_min),
        "days": cfg.days,
        "inWindow": in_window,
        "weekday": weekday,
        "minutes": minutes,
    })
}

fn telegram_json(cfg: &TelegramCfg, token_set: bool, notify: &NotifyState) -> Value {
    json!({
        "enabled": cfg.enabled,
        "chatId": cfg.chat_id,
        "tokenConfigured": token_set,
        "configured": cfg.enabled && token_set && !cfg.chat_id.trim().is_empty(),
        "cooldownSecs": cfg.cooldown_secs,
        "lastAttemptMs": notify.last_attempt_ms,
        "lastOkMs": notify.last_ok_ms,
        "lastError": notify.last_error,
    })
}

fn detection_json(min_confidence: f32) -> Value {
    json!({
        "minConfidence": min_confidence,
        "minPercent": (min_confidence * 100.0).round() as u32,
        "min": (MIN_CONFIDENCE_MIN * 100.0).round() as u32,
        "max": (MIN_CONFIDENCE_MAX * 100.0).round() as u32,
    })
}

/// Hilo que arranca y para la monitorización según el horario guardado.
/// Se ejecuta siempre; con el horario desactivado no hace nada.
pub fn spawn_scheduler(engine: Arc<Vision>, ctx: Weak<crate::Ctx>) {
    let spawned = thread::Builder::new()
        .name("ivms-vision-sched".into())
        .spawn(move || {
            let mut prev_inside = false;
            let mut retry_at: Option<Instant> = None;
            loop {
                let Some(ctx) = ctx.upgrade() else { return };
                let sched = engine
                    .config
                    .lock()
                    .map(|c| c.schedule.clone())
                    .unwrap_or_default();
                let (inside, _, _) = current_schedule_info(&sched);

                if inside {
                    let running = engine
                        .inner
                        .lock()
                        .map(|i| i.running)
                        .unwrap_or(false);
                    let retry_due = retry_at
                        .map(|t| t.elapsed() >= Duration::from_secs(30))
                        .unwrap_or(false);
                    if !running && (!prev_inside || retry_due) {
                        let nvr = ctx.nvr.lock().unwrap().clone();
                        match engine.start_with(nvr, 3, true) {
                            Ok(()) => {
                                crate::log_line(&format!(
                                    "visión: inicio automático por horario ({}–{})",
                                    fmt_hhmm(sched.start_min),
                                    fmt_hhmm(sched.end_min)
                                ));
                                retry_at = None;
                            }
                            Err(e) => {
                                crate::log_line(&format!(
                                    "visión: no se pudo iniciar por horario: {e}"
                                ));
                                retry_at = Some(Instant::now());
                            }
                        }
                    }
                } else if prev_inside {
                    let should_stop = {
                        let inner = engine.inner.lock().unwrap();
                        inner.running && (inner.auto_started || sched.enabled)
                    };
                    if should_stop {
                        engine.stop();
                        crate::log_line(
                            "visión: monitorización detenida al salir del horario",
                        );
                    }
                    retry_at = None;
                }
                prev_inside = inside;
                drop(ctx);
                thread::sleep(Duration::from_millis(SCHEDULE_TICK_MS));
            }
        });
    if let Err(e) = spawned {
        crate::log_line(&format!("visión: no se pudo crear el programador horario: {e}"));
    }
}

fn upsert_shot(pending: &mut Vec<PendingShot>, shot: PendingShot) {
    if let Some(old) = pending.iter_mut().find(|p| p.id == shot.id) {
        *old = shot;
    } else {
        pending.push(shot);
    }
}

/// Separa las capturas cuyo enfriamiento (por cámara) ya venció de las que
/// aún deben esperar. Anota la hora de envío de las elegidas y devuelve las
/// descartadas junto a los segundos que les faltaban.
fn select_due_shots(
    shots: Vec<PendingShot>,
    last_by_cam: &mut HashMap<String, u64>,
    now: u64,
    cooldown_ms: u64,
) -> (Vec<PendingShot>, Vec<(PendingShot, u64)>) {
    let mut ready = Vec::new();
    let mut skipped = Vec::new();
    for shot in shots {
        let last = last_by_cam.get(&shot.id).copied().unwrap_or(0);
        if last == 0 || now.saturating_sub(last) >= cooldown_ms {
            last_by_cam.insert(shot.id.clone(), now);
            ready.push(shot);
        } else {
            let remaining = cooldown_ms
                .saturating_sub(now.saturating_sub(last))
                .div_ceil(1000);
            skipped.push((shot, remaining));
        }
    }
    (ready, skipped)
}

fn stroke_rect(
    img: &mut image::RgbImage,
    x1: i32,
    y1: i32,
    x2: i32,
    y2: i32,
    thickness: i32,
    color: image::Rgb<u8>,
) {
    let (w, h) = img.dimensions();
    let x1 = x1.clamp(0, w.saturating_sub(1) as i32);
    let y1 = y1.clamp(0, h.saturating_sub(1) as i32);
    let x2 = x2.clamp(0, w.saturating_sub(1) as i32);
    let y2 = y2.clamp(0, h.saturating_sub(1) as i32);
    for t in 0..thickness {
        let yy1 = (y1 + t).min(h.saturating_sub(1) as i32);
        let yy2 = (y2 - t).max(0);
        for x in x1..=x2 {
            img.put_pixel(x as u32, yy1 as u32, color);
            img.put_pixel(x as u32, yy2 as u32, color);
        }
        let xx1 = (x1 + t).min(w.saturating_sub(1) as i32);
        let xx2 = (x2 - t).max(0);
        for y in y1..=y2 {
            img.put_pixel(xx1 as u32, y as u32, color);
            img.put_pixel(xx2 as u32, y as u32, color);
        }
    }
}

/// Dibuja las cajas sobre la captura para que el aviso muestre claramente
/// qué se detectó. Si algo falla, se envía la foto original.
fn annotate_jpeg(jpeg: &[u8], boxes: &[NormBox]) -> Option<Vec<u8>> {
    let mut img = image::load_from_memory(jpeg).ok()?.to_rgb8();
    let (w, h) = img.dimensions();
    if w == 0 || h == 0 {
        return None;
    }
    let thickness = ((w.min(h) as f32 * 0.006).round() as i32).clamp(2, 7);
    for b in boxes {
        let x1 = (b.x * w as f32) as i32;
        let y1 = (b.y * h as f32) as i32;
        let x2 = ((b.x + b.w) * w as f32) as i32;
        let y2 = ((b.y + b.h) * h as f32) as i32;
        stroke_rect(
            &mut img,
            x1 - 2,
            y1 - 2,
            x2 + 2,
            y2 + 2,
            thickness + 2,
            image::Rgb([0, 0, 0]),
        );
        stroke_rect(
            &mut img,
            x1,
            y1,
            x2,
            y2,
            thickness,
            image::Rgb([255, 59, 48]),
        );
    }
    let mut out = Vec::new();
    let mut enc = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 86);
    enc.encode_image(&img).ok()?;
    Some(out)
}

fn build_alert_photos(mut pending: Vec<PendingShot>, preview: bool) -> Vec<Photo> {
    pending.sort_by_key(|p| p.at_ms);
    let when = Local::now().format("%H:%M:%S").to_string();
    let names = pending
        .iter()
        .map(|p| format!("#{} {}", p.id, p.name))
        .collect::<Vec<_>>()
        .join(" · ");
    let best = pending
        .iter()
        .map(|p| p.confidence)
        .fold(0.0f32, f32::max);
    let title = if preview {
        "🧪 ivms-web · PRUEBA de aviso"
    } else {
        "🚨 ivms-web · Persona detectada"
    };
    let mut caption = format!(
        "{title}\n{when} · {} cámara(s) · conf. máx. {:.0}%\n{}",
        pending.len(),
        best * 100.0,
        names
    );
    if caption.chars().count() > 900 {
        caption = caption.chars().take(897).collect::<String>() + "…";
    }
    pending
        .into_iter()
        .enumerate()
        .map(|(i, shot)| {
            let bytes = annotate_jpeg(&shot.bytes, &shot.boxes).unwrap_or(shot.bytes);
            Photo {
                filename: format!("ivms-cam-{}.jpg", safe_file_id(&shot.id)),
                caption: if i == 0 { Some(caption.clone()) } else { None },
                bytes,
            }
        })
        .collect()
}

fn safe_file_id(id: &str) -> String {
    let cleaned: String = id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .take(24)
        .collect();
    if cleaned.is_empty() {
        "cam".into()
    } else {
        cleaned
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn maybe_mark_success(inner: &mut Inner, now: u64) {
    if !inner.running || inner.success_ms.is_some() {
        return;
    }
    let seen = inner.cameras.iter().filter(|c| c.seen_in_test).count();
    if seen >= inner.required {
        inner.success_ms = Some(now);
        let names: Vec<String> = inner
            .cameras
            .iter()
            .filter(|c| c.seen_in_test)
            .map(|c| format!("#{} {}", c.id, c.name))
            .collect();
        crate::log_line(&format!(
            "visión: PRUEBA SUPERADA · {} cámaras distintas detectaron persona: {}",
            seen,
            names.join(", ")
        ));
    }
}

fn discover_cameras(nvr: &Nvr) -> Result<Vec<Cam>, String> {
    let analog = nvr.client.channels().unwrap_or_default();
    let ip = nvr.client.ip_channels().unwrap_or_default();
    if analog.is_empty() && ip.is_empty() {
        return Err("no se pudieron consultar los canales del NVR".into());
    }

    let mut cameras = Vec::new();
    for (kind, list) in [("analog", &analog), ("ip", &ip)] {
        for ch in list {
            if !ch.has_video() {
                continue;
            }
            let name = ch
                .name
                .clone()
                .unwrap_or_else(|| format!("Cámara {}", ch.id));
            let mut attempts: Vec<Attempt> = Vec::new();

            if kind == "ip" {
                // El NVR antiguo no siempre sirve /picture de sus canales IP
                // (devuelve badXmlContent). Probamos primero la cámara directa.
                if let Some(ip_addr) = ch.ip.as_deref() {
                    if let Ok(client) = IsapiClient::new(
                        ip_addr,
                        80,
                        &nvr.user,
                        &nvr.password,
                        false,
                    ) {
                        let client = Arc::new(client);
                        for sid in [101u32, 102, 1] {
                            attempts.push(Attempt {
                                label: format!("IP directa {ip_addr} · canal {sid}"),
                                client: Arc::clone(&client),
                                stream_id: sid,
                            });
                        }
                    }
                }
            }

            for (sub, sid) in [
                (false, ch.stream_id(false)),
                (true, ch.stream_id(true)),
            ] {
                let Some(sid) = sid else { continue };
                if attempts
                    .iter()
                    .any(|a| Arc::ptr_eq(&a.client, &nvr.client) && a.stream_id == sid)
                {
                    continue;
                }
                attempts.push(Attempt {
                    label: format!("NVR · stream {sid}{}", if sub { " (sub)" } else { "" }),
                    client: Arc::clone(&nvr.client),
                    stream_id: sid,
                });
            }

            if attempts.is_empty() {
                continue;
            }
            cameras.push(Cam {
                id: ch.id.clone(),
                name,
                kind: kind.to_string(),
                attempts,
                source: None,
                width: 0,
                height: 0,
                last_update_ms: None,
                last_detect_ms: None,
                first_seen_ms: None,
                seen_in_test: false,
                count: 0,
                confidence: 0.0,
                boxes: Vec::new(),
                frames: 0,
                hits: 0,
                latency_ms: 0.0,
                fetch_ms: 0.0,
                image: Vec::new(),
                version: 0,
                error: None,
            });
        }
    }
    Ok(cameras)
}

struct Fetched {
    bytes: Vec<u8>,
    source: String,
    fetch_ms: f64,
}

fn fetch_first(attempts: &[Attempt]) -> Result<Fetched, String> {
    let mut last = String::from("sin fuentes de captura");
    for attempt in attempts {
        let t = Instant::now();
        match attempt.client.snapshot(attempt.stream_id) {
            Ok(bytes) if !bytes.is_empty() => {
                return Ok(Fetched {
                    bytes,
                    source: attempt.label.clone(),
                    fetch_ms: t.elapsed().as_secs_f64() * 1000.0,
                });
            }
            Ok(_) => last = format!("{}: captura vacía", attempt.label),
            Err(e) => {
                let mut msg = e.to_string();
                if let Some(first) = msg.lines().next() {
                    msg = first.trim().to_string();
                }
                if msg.chars().count() > 180 {
                    msg = msg.chars().take(180).collect::<String>() + "…";
                }
                last = format!("{}: {}", attempt.label, msg);
            }
        }
    }
    Err(last)
}

fn update_cam_error(inner: &mut Inner, idx: usize, error: String, now: u64) {
    if let Some(cam) = inner.cameras.get_mut(idx) {
        cam.error = Some(error);
        cam.count = 0;
        cam.confidence = 0.0;
        cam.boxes.clear();
        cam.latency_ms = 0.0;
        cam.fetch_ms = 0.0;
        cam.last_update_ms = Some(now);
    }
}

fn worker(engine: Arc<Vision>, gen: u64) {
    let is_current = || engine.generation.load(Ordering::SeqCst) == gen;

    let t_load = Instant::now();
    let mut session = match load_session() {
        Ok(v) => v,
        Err(e) => {
            if is_current() {
                let mut inner = engine.inner.lock().unwrap();
                inner.running = false;
                inner.stopped_ms = Some(now_ms());
                inner.model_error = Some(e.clone());
                inner.error = Some(e.clone());
            }
            crate::log_line(&format!("visión: error al cargar el modelo: {e}"));
            return;
        }
    };
    crate::log_line(&format!(
        "visión: modelo cargado en {:.0} ms",
        t_load.elapsed().as_secs_f64() * 1000.0
    ));
    if !is_current() {
        return;
    }
    {
        let mut inner = engine.inner.lock().unwrap();
        inner.model_loaded = true;
        inner.model_error = None;
        inner.error = None;
    }

    // Calentamiento: inicializa los kernels antes de la primera captura real.
    if let Ok(tensor) = Tensor::from_array((
        [1usize, 3, INPUT, INPUT],
        vec![0f32; 3 * INPUT * INPUT],
    )) {
        if let Err(e) = session.run(ort::inputs![tensor]) {
            crate::log_line(&format!("visión: aviso de calentamiento: {e}"));
        }
    }

    let mut cycle: u64 = 0;
    let mut last_log = Instant::now();
    let mut pending: Vec<PendingShot> = Vec::new();
    let mut burst_deadline: Option<u64> = None;
    // Última vez que se envió aviso de cada cámara (enfriamiento por cámara).
    let mut last_alert_by_cam: HashMap<String, u64> = HashMap::new();

    while is_current() {
        let t_cycle = Instant::now();
        let min_confidence = engine
            .config
            .lock()
            .map(|c| c.min_confidence)
            .unwrap_or(DEFAULT_MIN_CONFIDENCE);
        let tg = engine.telegram_ready();
        if tg.is_none() {
            pending.clear();
            burst_deadline = None;
        }
        let mut detections: Vec<(bool, PendingShot)> = Vec::new();
        let jobs: Vec<(usize, Vec<Attempt>)> = {
            let inner = engine.inner.lock().unwrap();
            inner
                .cameras
                .iter()
                .enumerate()
                .map(|(idx, cam)| (idx, cam.attempts.clone()))
                .collect()
        };
        let n = jobs.len();
        let results: Vec<(usize, Result<Fetched, String>)> = thread::scope(|scope| {
            let handles: Vec<_> = jobs
                .into_iter()
                .map(|(idx, attempts)| {
                    scope.spawn(move || (idx, fetch_first(&attempts)))
                })
                .collect();
            handles
                .into_iter()
                .filter_map(|h| h.join().ok())
                .collect()
        });
        let mut ordered: Vec<Option<Result<Fetched, String>>> =
            (0..n).map(|_| None).collect();
        for (idx, result) in results {
            if idx < n {
                ordered[idx] = Some(result);
            }
        }

        for (idx, result) in ordered.into_iter().enumerate() {
            if !is_current() {
                return;
            }
            let Some(result) = result else { continue };
            match result {
                Ok(fetched) => {
                    let t_inf = Instant::now();
                    match detect(&mut session, &fetched.bytes, min_confidence) {
                        Ok(det) => {
                            let infer_ms = t_inf.elapsed().as_secs_f64() * 1000.0;
                            let now = now_ms();
                            if !is_current() {
                                return;
                            }
                            let mut inner = engine.inner.lock().unwrap();
                            let mut shot_for_cycle: Option<(bool, PendingShot)> = None;
                            if let Some(cam) = inner.cameras.get_mut(idx) {
                                let boxes_count = det.boxes.len() as u32;
                                let max_conf = det
                                    .boxes
                                    .iter()
                                    .map(|b| b.score)
                                    .fold(0.0f32, f32::max);
                                let prev_detect_ms = cam.last_detect_ms;
                                let prev_count = cam.count;
                                cam.image = fetched.bytes;
                                cam.version = cam.version.wrapping_add(1);
                                cam.width = det.width;
                                cam.height = det.height;
                                cam.source = Some(fetched.source);
                                cam.count = boxes_count;
                                cam.confidence = max_conf;
                                cam.boxes = det.boxes;
                                cam.latency_ms = infer_ms;
                                cam.fetch_ms = fetched.fetch_ms;
                                cam.frames = cam.frames.saturating_add(1);
                                cam.last_update_ms = Some(now);
                                cam.error = None;
                                if boxes_count > 0 {
                                    let is_new = prev_detect_ms
                                        .map(|t| now.saturating_sub(t) > EPISODE_GAP_MS)
                                        .unwrap_or(true);
                                    cam.hits = cam.hits.saturating_add(1);
                                    cam.last_detect_ms = Some(now);
                                    if cam.first_seen_ms.is_none() {
                                        cam.first_seen_ms = Some(now);
                                    }
                                    cam.seen_in_test = true;
                                    // Un episodio nuevo por cámara (tras más de
                                    // ~8 s sin ver a nadie) sí es un evento
                                    // registrable aunque ya se viera antes.
                                    if is_new {
                                        crate::log_line(&format!(
                                            "visión: cámara #{} {} detectó persona (conf {:.0} %)",
                                            cam.id,
                                            cam.name,
                                            max_conf * 100.0
                                        ));
                                    }
                                    if tg.is_some() {
                                        shot_for_cycle = Some((
                                            is_new,
                                            PendingShot {
                                                id: cam.id.clone(),
                                                name: cam.name.clone(),
                                                boxes: cam.boxes.clone(),
                                                confidence: max_conf,
                                                bytes: cam.image.clone(),
                                                at_ms: now,
                                            },
                                        ));
                                    }
                                } else if prev_count > 0 {
                                    crate::log_line(&format!(
                                        "visión: cámara #{} {} sin personas (episodio cerrado)",
                                        cam.id, cam.name
                                    ));
                                }
                            }
                            if let Some(shot) = shot_for_cycle {
                                detections.push(shot);
                            }
                            maybe_mark_success(&mut inner, now);
                        }
                        Err(e) => {
                            let mut inner = engine.inner.lock().unwrap();
                            update_cam_error(&mut inner, idx, e, now_ms());
                        }
                    }
                }
                Err(e) => {
                    let mut inner = engine.inner.lock().unwrap();
                    update_cam_error(&mut inner, idx, e, now_ms());
                }
            }
        }

        if !is_current() {
            return;
        }

        // Avisos Telegram: se agrupan las cámaras que detectan en una ráfaga
        // corta y se envía un único aviso con sus capturas anotadas.
        let now_evt = now_ms();
        if tg.is_some() {
            if !detections.is_empty() {
                if burst_deadline.is_none() {
                    if detections.iter().any(|(is_new, _)| *is_new) {
                        for (is_new, shot) in detections {
                            if is_new {
                                upsert_shot(&mut pending, shot);
                            }
                        }
                        if !pending.is_empty() {
                            burst_deadline = Some(now_evt.saturating_add(EVENT_BURST_MS));
                        }
                    }
                } else {
                    for (is_new, shot) in detections {
                        if is_new || pending.iter().any(|p| p.id == shot.id) {
                            upsert_shot(&mut pending, shot);
                        }
                    }
                }
            }
            if let Some(deadline) = burst_deadline {
                if now_evt >= deadline {
                    burst_deadline = None;
                    if !pending.is_empty() {
                        let shots = std::mem::take(&mut pending);
                        if let Some((token, chat_id, cooldown)) = engine.telegram_ready() {
                            let cd_ms = cooldown.saturating_mul(1000);
                            let (ready, skipped) = select_due_shots(
                                shots,
                                &mut last_alert_by_cam,
                                now_evt,
                                cd_ms,
                            );
                            for (shot, remaining) in skipped {
                                crate::log_line(&format!(
                                    "visión: aviso Telegram de #{} {} omitido por enfriamiento (faltan {} s)",
                                    shot.id, shot.name, remaining
                                ));
                            }
                            if !ready.is_empty() {
                                let n_shots = ready.len();
                                engine.note_alert_attempt(now_evt);
                                let engine2 = Arc::clone(&engine);
                                let spawned = thread::Builder::new()
                                    .name("ivms-telegram".into())
                                    .spawn(move || {
                                        let photos = build_alert_photos(ready, false);
                                        match telegram::send_photos(&token, &chat_id, &photos) {
                                            Ok(n) => {
                                                crate::log_line(&format!(
                                                    "visión: aviso Telegram enviado ({n} cámara(s))"
                                                ));
                                                engine2.note_alert_ok(now_ms());
                                            }
                                            Err(e) => {
                                                crate::log_line(&format!(
                                                    "visión: fallo al enviar aviso Telegram: {e}"
                                                ));
                                                engine2.note_alert_err(&e);
                                            }
                                        }
                                    });
                                if let Err(e) = spawned {
                                    let msg = format!("no se pudo lanzar el envío a Telegram: {e}");
                                    crate::log_line(&format!("visión: {msg}"));
                                    engine.note_alert_err(&msg);
                                } else {
                                    crate::log_line(&format!(
                                        "visión: preparando aviso Telegram de {n_shots} cámara(s)"
                                    ));
                                }
                            }
                        }
                    }
                }
            }
        } else {
            pending.clear();
            burst_deadline = None;
        }

        cycle = cycle.saturating_add(1);
        if !is_current() {
            return;
        }
        {
            let mut inner = engine.inner.lock().unwrap();
            inner.cycles = cycle;
            inner.cycle_ms = Some(t_cycle.elapsed().as_secs_f64() * 1000.0);
            if last_log.elapsed() >= Duration::from_secs(15) {
                let now = now_ms();
                let active = inner
                    .cameras
                    .iter()
                    .filter(|c| {
                        inner.running
                            && c.count > 0
                            && c.last_update_ms
                                .map(|t| now.saturating_sub(t) <= ACTIVE_FRESH_MS)
                                .unwrap_or(false)
                    })
                    .count();
                let seen = inner.cameras.iter().filter(|c| c.seen_in_test).count();
                let errors = inner
                    .cameras
                    .iter()
                    .filter(|c| c.error.is_some())
                    .count();
                crate::log_line(&format!(
                    "visión: ciclo {} · {:.0} ms · ahora {} · en prueba {}/{} · errores {}",
                    cycle,
                    inner.cycle_ms.unwrap_or(0.0),
                    active,
                    seen,
                    inner.required,
                    errors
                ));
                last_log = Instant::now();
            }
        }
        thread::sleep(Duration::from_millis(40));
    }
}

// ---------------------------------------------------------------------------
// Carga del modelo y del runtime
// ---------------------------------------------------------------------------

fn find_model_path() -> Result<PathBuf, String> {
    if let Ok(p) = std::env::var("IVMS_VISION_MODEL") {
        let p = PathBuf::from(p.trim());
        if p.is_file() {
            return Ok(p);
        }
        return Err(format!(
            "IVMS_VISION_MODEL apunta a un fichero inexistente: {}",
            p.display()
        ));
    }
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            candidates.push(dir.join("assets").join("vision").join("yolox_nano.onnx"));
            candidates.push(dir.join("models").join("yolox_nano.onnx"));
            candidates.push(dir.join("yolox_nano.onnx"));
        }
    }
    if let Ok(cwd) = std::env::current_dir() {
        candidates.push(
            cwd.join("ivms-rs")
                .join("ivms-web")
                .join("assets")
                .join("vision")
                .join("yolox_nano.onnx"),
        );
        candidates.push(cwd.join("assets").join("vision").join("yolox_nano.onnx"));
    }
    candidates
        .into_iter()
        .find(|p| p.is_file())
        .ok_or_else(|| {
            "no se encontró yolox_nano.onnx; define IVMS_VISION_MODEL o colócalo en assets/vision/"
                .to_string()
        })
}

fn find_runtime_path() -> Result<Option<PathBuf>, String> {
    if let Ok(p) = std::env::var("IVMS_VISION_RUNTIME") {
        let p = PathBuf::from(p.trim());
        if p.is_file() {
            return Ok(Some(p));
        }
        return Err(format!(
            "IVMS_VISION_RUNTIME apunta a un fichero inexistente: {}",
            p.display()
        ));
    }
    let name = if cfg!(windows) {
        "onnxruntime.dll"
    } else {
        "libonnxruntime.so"
    };
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            candidates.push(dir.join(name));
            candidates.push(dir.join("runtime").join(name));
            candidates.push(dir.join("lib").join(name));
        }
    }
    if let Ok(cwd) = std::env::current_dir() {
        candidates.push(cwd.join(name));
        candidates.push(cwd.join("runtime").join(name));
    }
    Ok(candidates.into_iter().find(|p| p.is_file()))
}

fn load_session() -> Result<Session, String> {
    let model_path = find_model_path()?;
    let env = ensure_env()?;
    let threads = std::thread::available_parallelism()
        .map(|n| n.get().min(8))
        .unwrap_or(4);
    let builder = Session::builder(&env).map_err(|e| format!("sesión ONNX: {e}"))?;
    let mut builder = builder
        .with_intra_threads(threads)
        .map_err(|e| format!("hilos ONNX: {e}"))?;
    let session = builder.commit_from_file(&model_path).map_err(|e| {
        format!(
            "no se pudo cargar el modelo {}: {e}",
            model_path.display()
        )
    })?;
    Ok(session)
}

/// ONNX Runtime solo permite crear un `Environment` por proceso, así que se
/// conserva durante toda la vida de ivms-web y se reutiliza al reiniciar la
/// prueba. El runtime dinámico también queda cargado una sola vez.
fn ensure_env() -> Result<ort::environment::Environment, String> {
    use ort::environment::Environment;
    static ENV: std::sync::Mutex<Option<Environment>> = std::sync::Mutex::new(None);
    let mut guard = ENV
        .lock()
        .map_err(|_| "cerrojo de ONNX Runtime envenenado".to_string())?;
    if let Some(env) = guard.as_ref() {
        return Ok(env.clone());
    }
    let runtime = find_runtime_path()?;
    let env = match runtime {
        Some(path) => ort::init_from(&path)
            .map_err(|e| {
                format!(
                    "no se pudo cargar ONNX Runtime desde {}: {e}",
                    path.display()
                )
            })?
            .with_name("ivms-web")
            .build()
            .map_err(|e| format!("ONNX Runtime: {e}"))?,
        None => ort::init()
            .with_name("ivms-web")
            .build()
            .map_err(|e| format!("ONNX Runtime: {e}"))?,
    };
    *guard = Some(env.clone());
    Ok(env)
}

// ---------------------------------------------------------------------------
// Preprocesado, inferencia y postprocesado YOLOX-Nano
// ---------------------------------------------------------------------------

struct RawDet {
    score: f32,
    x1: f32,
    y1: f32,
    x2: f32,
    y2: f32,
}

struct DetectResult {
    width: u32,
    height: u32,
    boxes: Vec<NormBox>,
}

/// Redimensiona con letterbox (relleno 114) y devuelve CHW BGR en 0..255.
/// YOLOX no normaliza a 0..1: la red espera los valores de píxel originales.
fn preprocess(img: &image::RgbImage) -> (Vec<f32>, f32) {
    let (w, h) = (img.width(), img.height());
    let ratio = (INPUT as f32 / w as f32).min(INPUT as f32 / h as f32);
    let new_w = ((w as f32 * ratio) as u32).clamp(1, INPUT as u32);
    let new_h = ((h as f32 * ratio) as u32).clamp(1, INPUT as u32);
    let resized = image::imageops::resize(img, new_w, new_h, image::imageops::FilterType::Triangle);

    let plane = INPUT * INPUT;
    let mut data = vec![PAD; 3 * plane];
    for y in 0..new_h as usize {
        let row = y * INPUT;
        for x in 0..new_w as usize {
            let p = resized.get_pixel(x as u32, y as u32);
            let idx = row + x;
            data[idx] = p[2] as f32;
            data[plane + idx] = p[1] as f32;
            data[2 * plane + idx] = p[0] as f32;
        }
    }
    (data, ratio)
}

fn iou(a: &RawDet, b: &RawDet) -> f32 {
    let ix1 = a.x1.max(b.x1);
    let iy1 = a.y1.max(b.y1);
    let ix2 = a.x2.min(b.x2);
    let iy2 = a.y2.min(b.y2);
    let inter = (ix2 - ix1).max(0.0) * (iy2 - iy1).max(0.0);
    let area_a = (a.x2 - a.x1).max(0.0) * (a.y2 - a.y1).max(0.0);
    let area_b = (b.x2 - b.x1).max(0.0) * (b.y2 - b.y1).max(0.0);
    let union = area_a + area_b - inter;
    if union <= 0.0 {
        0.0
    } else {
        inter / union
    }
}

fn decode(
    dims: &[i64],
    data: &[f32],
    ratio: f32,
    img_w: u32,
    img_h: u32,
    conf_threshold: f32,
) -> Result<Vec<NormBox>, String> {
    if dims.len() != 3 || dims[0] != 1 {
        return Err(format!("forma de salida inesperada: {dims:?}"));
    }
    let (a, b) = (dims[1], dims[2]);
    let (n, transposed) = if b == CHANNELS as i64 {
        (a as usize, false)
    } else if a == CHANNELS as i64 {
        (b as usize, true)
    } else {
        return Err(format!("salida incompatible: {dims:?}"));
    };
    if n != ANCHORS {
        return Err(format!("se esperaban {ANCHORS} anclas y llegaron {n}"));
    }
    if data.len() < n * CHANNELS {
        return Err(format!(
            "salida truncada: {} valores para {} anclas",
            data.len(),
            n
        ));
    }
    let at = |i: usize, c: usize| -> f32 {
        if transposed {
            data[c * n + i]
        } else {
            data[i * CHANNELS + c]
        }
    };

    let mut raw: Vec<RawDet> = Vec::new();
    let mut idx = 0usize;
    for stride in [8u32, 16, 32] {
        let grid = (INPUT as u32) / stride;
        for gy in 0..grid {
            for gx in 0..grid {
                let score = at(idx, 4) * at(idx, 5);
                if score >= conf_threshold {
                    let cx = (at(idx, 0) + gx as f32) * stride as f32;
                    let cy = (at(idx, 1) + gy as f32) * stride as f32;
                    let bw = at(idx, 2).exp() * stride as f32;
                    let bh = at(idx, 3).exp() * stride as f32;
                    let x1 = ((cx - bw * 0.5) / ratio).clamp(0.0, img_w as f32);
                    let y1 = ((cy - bh * 0.5) / ratio).clamp(0.0, img_h as f32);
                    let x2 = ((cx + bw * 0.5) / ratio).clamp(0.0, img_w as f32);
                    let y2 = ((cy + bh * 0.5) / ratio).clamp(0.0, img_h as f32);
                    if x2 - x1 >= 3.0 && y2 - y1 >= 3.0 {
                        raw.push(RawDet {
                            score,
                            x1,
                            y1,
                            x2,
                            y2,
                        });
                    }
                }
                idx += 1;
            }
        }
    }

    raw.sort_by(|a, b| {
        b.score
            .partial_cmp(&a.score)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    let mut kept: Vec<RawDet> = Vec::new();
    for det in raw {
        if kept.iter().all(|k| iou(k, &det) <= NMS_IOU) {
            kept.push(det);
        }
    }

    let iw = img_w as f32;
    let ih = img_h as f32;
    Ok(kept
        .into_iter()
        .map(|d| NormBox {
            x: d.x1 / iw,
            y: d.y1 / ih,
            w: (d.x2 - d.x1) / iw,
            h: (d.y2 - d.y1) / ih,
            score: d.score,
        })
        .collect())
}

fn detect(
    session: &mut Session,
    jpeg: &[u8],
    min_confidence: f32,
) -> Result<DetectResult, String> {
    let img = image::load_from_memory(jpeg)
        .map_err(|e| format!("JPEG inválido: {e}"))?
        .to_rgb8();
    let (w, h) = (img.width(), img.height());
    if w == 0 || h == 0 {
        return Err("captura vacía".into());
    }
    let (data, ratio) = preprocess(&img);
    let tensor = Tensor::from_array(([1usize, 3, INPUT, INPUT], data))
        .map_err(|e| format!("tensor de entrada: {e}"))?;
    let outputs = session
        .run(ort::inputs![tensor])
        .map_err(|e| format!("inferencia: {e}"))?;
    let (shape, values) = outputs[0]
        .try_extract_tensor::<f32>()
        .map_err(|e| format!("salida del modelo: {e}"))?;
    let dims: Vec<i64> = shape.iter().copied().collect();
    let boxes = decode(&dims, values, ratio, w, h, min_confidence)?;
    Ok(DetectResult {
        width: w,
        height: h,
        boxes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_formats_hhmm() {
        assert_eq!(parse_hhmm("08:00"), Some(480));
        assert_eq!(parse_hhmm(" 23:59 "), Some(1439));
        assert_eq!(parse_hhmm("24:00"), None);
        assert_eq!(parse_hhmm("12:60"), None);
        assert_eq!(parse_hhmm("abc"), None);
        assert_eq!(fmt_hhmm(480), "08:00");
        assert_eq!(fmt_hhmm(1439), "23:59");
    }

    #[test]
    fn schedule_window_handles_days_and_midnight() {
        let mut cfg = ScheduleCfg {
            enabled: true,
            start_min: 8 * 60,
            end_min: 18 * 60,
            days: [true; 7],
        };
        assert!(!schedule_in_window(&cfg, 0, 7 * 60 + 59));
        assert!(schedule_in_window(&cfg, 0, 8 * 60));
        assert!(schedule_in_window(&cfg, 0, 17 * 60 + 59));
        assert!(!schedule_in_window(&cfg, 0, 18 * 60));

        cfg.days = [false; 7];
        cfg.days[0] = true;
        assert!(schedule_in_window(&cfg, 0, 9 * 60));
        assert!(!schedule_in_window(&cfg, 1, 9 * 60));

        // Ventana que cruza medianoche: 22:00–06:00.
        cfg.days = [true; 7];
        cfg.start_min = 22 * 60;
        cfg.end_min = 6 * 60;
        assert!(schedule_in_window(&cfg, 3, 23 * 60));
        assert!(schedule_in_window(&cfg, 3, 5 * 60 + 59));
        assert!(!schedule_in_window(&cfg, 3, 6 * 60));
        assert!(!schedule_in_window(&cfg, 3, 12 * 60));

        // Inicio == fin: todo el día en los días elegidos.
        cfg.end_min = cfg.start_min;
        assert!(schedule_in_window(&cfg, 2, 0));
        assert!(schedule_in_window(&cfg, 2, 12 * 60));

        cfg.enabled = false;
        assert!(!schedule_in_window(&cfg, 2, 12 * 60));
    }

    #[test]
    fn config_roundtrip_and_defaults() {
        let dir = std::env::temp_dir().join(format!(
            "ivms-vision-test-{}-{}",
            std::process::id(),
            now_ms()
        ));
        let path = dir.join("vision.json");
        let missing = load_vision_config(&path);
        assert!(!missing.schedule.enabled);
        assert!(!missing.telegram.enabled);
        assert!(missing.telegram.chat_id.is_empty());
        assert!((missing.min_confidence - DEFAULT_MIN_CONFIDENCE).abs() < 1e-6);

        let cfg = VisionConfig {
            schedule: ScheduleCfg {
                enabled: true,
                start_min: 22 * 60,
                end_min: 6 * 60,
                days: [true, false, true, false, true, false, true],
            },
            telegram: TelegramCfg {
                enabled: true,
                chat_id: "123456".into(),
                cooldown_secs: 120,
            },
            min_confidence: 0.55,
        };
        save_vision_config(&path, &cfg).unwrap();
        let text = fs::read_to_string(&path).unwrap();
        assert!(!text.contains("token"), "el token nunca va en vision.json");
        let loaded = load_vision_config(&path);
        assert!(loaded.schedule.enabled);
        assert_eq!(loaded.schedule.start_min, 22 * 60);
        assert_eq!(loaded.schedule.end_min, 6 * 60);
        assert_eq!(
            loaded.schedule.days,
            [true, false, true, false, true, false, true]
        );
        assert!(loaded.telegram.enabled);
        assert_eq!(loaded.telegram.chat_id, "123456");
        assert_eq!(loaded.telegram.cooldown_secs, 120);
        assert!((loaded.min_confidence - 0.55).abs() < 1e-6);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn confidence_threshold_filters_weak_detections() {
        let mut data = vec![0f32; ANCHORS * CHANNELS];
        // Ancla 0: caja de 160×160 px con confianza 35 %.
        data[0] = 0.0; // cx
        data[1] = 0.0; // cy
        data[2] = 20f32.ln(); // bw
        data[3] = 20f32.ln(); // bh
        data[4] = 0.35; // objectness
        data[5] = 1.0; // person
        let dims = [1i64, ANCHORS as i64, CHANNELS as i64];
        let low = decode(&dims, &data, 1.0, INPUT as u32, INPUT as u32, 0.34).unwrap();
        assert_eq!(low.len(), 1);
        assert!((low[0].score - 0.35).abs() < 1e-5);
        let high = decode(&dims, &data, 1.0, INPUT as u32, INPUT as u32, 0.40).unwrap();
        assert!(high.is_empty(), "35 % no debe superar el umbral de 40 %");
    }

    #[test]
    fn annotated_jpeg_changes_pixels_inside_box() {        let img = image::RgbImage::from_pixel(200, 100, image::Rgb([20, 30, 40]));
        let mut src = Vec::new();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut src, 95)
            .encode_image(&img)
            .unwrap();
        let out = annotate_jpeg(
            &src,
            &[NormBox {
                x: 0.25,
                y: 0.2,
                w: 0.5,
                h: 0.6,
                score: 0.9,
            }],
        )
        .expect("debe anotar la imagen");
        assert!(!out.is_empty());
        // La imagen resultante se puede volver a decodificar.
        let decoded = image::load_from_memory(&out).unwrap().to_rgb8();
        assert_eq!(decoded.dimensions(), (200, 100));
        // En el borde izquierdo de la caja (x≈50) debe haber rojo del marco.
        let px = decoded.get_pixel(50, 45);
        assert!(px[0] > 180 && px[1] < 120, "píxel del marco: {px:?}");
    }

    #[test]
    fn alert_caption_marks_preview() {
        fn shot() -> PendingShot {
            PendingShot {
                id: "1".into(),
                name: "Camera 01".into(),
                boxes: Vec::new(),
                confidence: 0.62,
                bytes: vec![0xff, 0xd8, 0xff, 0xd9],
                at_ms: 1,
            }
        }
        let normal = build_alert_photos(vec![shot()], false);
        let preview = build_alert_photos(vec![shot()], true);
        let ncap = normal[0].caption.clone().unwrap();
        let pcap = preview[0].caption.clone().unwrap();
        assert!(ncap.starts_with("🚨"), "{ncap}");
        assert!(ncap.contains("Persona detectada"), "{ncap}");
        assert!(pcap.starts_with("🧪"), "{pcap}");
        assert!(pcap.contains("PRUEBA"), "{pcap}");
        assert_eq!(preview[0].filename, "ivms-cam-1.jpg");
    }

    #[test]
    fn per_camera_cooldown_does_not_block_other_cameras() {
        fn shot(id: &str) -> PendingShot {
            PendingShot {
                id: id.into(),
                name: format!("Camera {id}"),
                boxes: Vec::new(),
                confidence: 0.5,
                bytes: Vec::new(),
                at_ms: 0,
            }
        }
        let mut last = HashMap::new();
        let (ready, skipped) = select_due_shots(vec![shot("1")], &mut last, 1_000, 60_000);
        assert_eq!(ready.len(), 1);
        assert!(skipped.is_empty());

        // 10 s después, la cámara 2 sí pasa y la 1 sigue en espera.
        let (ready, skipped) =
            select_due_shots(vec![shot("1"), shot("2")], &mut last, 11_000, 60_000);
        assert_eq!(ready.len(), 1);
        assert_eq!(ready[0].id, "2");
        assert_eq!(skipped.len(), 1);
        assert_eq!(skipped[0].0.id, "1");
        assert_eq!(skipped[0].1, 50);

        // Pasado el minuto, la cámara 1 vuelve a poder avisar.
        let (ready, _) = select_due_shots(vec![shot("1")], &mut last, 61_500, 60_000);
        assert_eq!(ready.len(), 1);
    }

    #[test]
    fn telegram_preview_without_token_explains_it() {
        let dir = std::env::temp_dir().join(format!(
            "ivms-vision-preview-{}-{}",
            std::process::id(),
            now_ms()
        ));
        let engine = Vision::new(dir);
        let err = engine.telegram_preview().unwrap_err();
        assert!(err.contains("token"), "{err}");
    }
}


