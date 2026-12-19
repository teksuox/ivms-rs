//! Icono en el área de notificaciones de Linux (StatusNotifierItem).
//!
//! Equivalente a la bandeja de Windows: el proceso no necesita terminal
//! (lo lanza systemd `--user` o el arranque de la sesión), un clic abre el
//! panel en el navegador y el menú permite salir de forma ordenada.
//!
//! Si no hay sesión gráfica (servicio sin escritorio, entorno sin SNI),
//! `run` se queda aparcado y el servidor sigue funcionando sin icono:
//! la bandeja es un ancla visible, nunca una dependencia.

use ksni::blocking::TrayMethods;
use ksni::menu::StandardItem;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

struct PanelTray {
    url: String,
    label: String,
    exit: Arc<AtomicBool>,
}

impl ksni::Tray for PanelTray {
    fn id(&self) -> String {
        "ivms-web".into()
    }

    fn title(&self) -> String {
        self.label.clone()
    }

    fn icon_name(&self) -> String {
        // El instalador deja `ivms-web` en el tema de iconos del usuario
        // (~/.local/share/icons/hicolor/.../apps/ivms-web.png|svg).
        "ivms-web".into()
    }

    fn activate(&mut self, _x: i32, _y: i32) {
        crate::open_browser(&self.url);
    }

    fn menu(&self) -> Vec<ksni::MenuItem<Self>> {
        let exit = Arc::clone(&self.exit);
        let url = self.url.clone();
        vec![
            StandardItem {
                label: "Abrir panel".into(),
                icon_name: "ivms-web".into(),
                activate: Box::new(move |_| crate::open_browser(&url)),
                ..Default::default()
            }
            .into(),
            ksni::MenuItem::Separator,
            StandardItem {
                label: "Salir".into(),
                icon_name: "application-exit".into(),
                activate: Box::new(move |_| {
                    exit.store(true, Ordering::SeqCst);
                }),
                ..Default::default()
            }
            .into(),
        ]
    }
}

/// Publica el icono y espera hasta «Salir». Sin sesión gráfica usable,
/// aparca para siempre (el HTTP corre en su propio hilo).
pub fn run(url: &str, label: &str) {
    // El watcher SNI solo existe en una sesión de escritorio. Sin bus de
    // sesión no hay bandeja posible: no se intenta siquiera.
    if std::env::var_os("DBUS_SESSION_BUS_ADDRESS").is_none()
        && std::env::var_os("XDG_RUNTIME_DIR").is_none()
    {
        loop {
            std::thread::park();
        }
    }

    let exit = Arc::new(AtomicBool::new(false));
    let tray = PanelTray {
        url: url.to_string(),
        label: label.to_string(),
        exit: Arc::clone(&exit),
    };

    // assume_sni_available: al iniciar sesión el watcher puede tardar unos
    // instantes; si no está, ksni avisa y reaparece cuando llegue.
    match tray.assume_sni_available(true).spawn() {
        Ok(handle) => {
            crate::log_line("bandeja: icono activo (clic = abrir el panel)");
            while !exit.load(Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(200));
            }
            handle.shutdown().wait();
        }
        Err(e) => {
            crate::log_line(&format!(
                "bandeja no disponible ({e}); el panel sigue sin icono"
            ));
            loop {
                std::thread::park();
            }
        }
    }
}
