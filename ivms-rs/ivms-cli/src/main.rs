//! CLI `ivms`: cliente ISAPI/RTSP para equipos Hikvision.

use anyhow::{bail, Context, Result};
use clap::{Parser, Subcommand, ValueEnum};
use ivms_core::{live_url, IsapiClient, RtspStyle, StreamType};

#[derive(Parser)]
#[command(
    name = "ivms",
    version,
    about = "Cliente ISAPI/RTSP para equipos Hikvision (reescrito en Rust)",
    long_about = "Habla directamente con el equipo por ISAPI (HTTP + Digest) y genera\n\
                  URLs RTSP, sin necesidad de iVMS-4200 ni de las SDK propietarias."
)]
struct Cli {
    /// IP o URL del equipo (ej. 192.168.1.64 o https://camara.local)
    #[arg(long, global = true, env = "IVMS_HOST")]
    host: Option<String>,

    /// Puerto HTTP del equipo
    #[arg(long, global = true, default_value_t = 8000, env = "IVMS_PORT")]
    port: u16,

    /// Usuario
    #[arg(long, global = true, default_value = "admin", env = "IVMS_USER")]
    user: String,

    /// Contraseña (preferible usar la variable de entorno IVMS_PASSWORD)
    #[arg(long, global = true, env = "IVMS_PASSWORD")]
    password: Option<String>,

    /// Ignorar errores de certificado TLS (equipos con autofirmado)
    #[arg(long, global = true)]
    insecure: bool,

    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Muestra la información del equipo (deviceInfo)
    Info,
    /// Lista los canales de vídeo
    Channels,
    /// Genera la URL RTSP de un canal
    StreamUrl {
        /// Canal lógico (1, 2, …)
        #[arg(default_value_t = 1)]
        channel: u32,
        /// Tramo de stream
        #[arg(long, value_enum, default_value_t = StreamArg::Main)]
        stream: StreamArg,
        /// Estilo de URL
        #[arg(long, value_enum, default_value_t = StyleArg::Isapi)]
        style: StyleArg,
        /// Incluir usuario/contraseña en la URL
        #[arg(long)]
        with_credentials: bool,
        /// Puerto RTSP
        #[arg(long, default_value_t = 554)]
        rtsp_port: u16,
    },
    /// Control PTZ: mueve y detiene tras una duración
    #[command(name = "ptz")]
    PtZ {
        /// Canal lógico
        #[arg(default_value_t = 1)]
        channel: u32,
        /// Pan: -1..1
        #[arg(long, default_value_t = 0.0)]
        pan: f64,
        /// Tilt: -1..1
        #[arg(long, default_value_t = 0.0)]
        tilt: f64,
        /// Zoom: -1..1
        #[arg(long, default_value_t = 0.0)]
        zoom: f64,
        /// Duración en segundos antes de detener
        #[arg(long, default_value_t = 1.0)]
        seconds: f64,
    },
    /// Prueba de conectividad: deviceInfo + canales + URL de ejemplo
    Probe {
        /// Canal de ejemplo para la URL RTSP
        #[arg(default_value_t = 1)]
        channel: u32,
    },
}

#[derive(Copy, Clone, PartialEq, Eq, ValueEnum)]
enum StreamArg {
    Main,
    Sub,
}

impl From<StreamArg> for StreamType {
    fn from(s: StreamArg) -> Self {
        match s {
            StreamArg::Main => StreamType::Main,
            StreamArg::Sub => StreamType::Sub,
        }
    }
}

#[derive(Copy, Clone, PartialEq, Eq, ValueEnum)]
enum StyleArg {
    /// rtsp://…/Streaming/Channels/101 (ISAPI, actual)
    Isapi,
    /// rtsp://…/PSIA/Streaming/channels/101 (heredado)
    Psia,
}

impl From<StyleArg> for RtspStyle {
    fn from(s: StyleArg) -> Self {
        match s {
            StyleArg::Isapi => RtspStyle::Isapi,
            StyleArg::Psia => RtspStyle::Psia,
        }
    }
}

fn connect(cli: &Cli) -> Result<IsapiClient> {
    let host = cli
        .host
        .as_deref()
        .context("falta --host (o la variable IVMS_HOST)")?;
    let password = cli
        .password
        .clone()
        .or_else(|| std::env::var("IVMS_PASSWORD").ok())
        .context("falta la contraseña (usa la variable de entorno IVMS_PASSWORD)")?;

    IsapiClient::new(host, cli.port, &cli.user, &password, cli.insecure)
        .map_err(anyhow::Error::from)
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    match &cli.command {
        Command::Info => {
            let client = connect(&cli)?;
            let info = client.device_info().context("no se pudo leer deviceInfo")?;
            println!("Equipo:      {}", client.base_url());
            println!(
                "Nombre:      {}",
                info.device_name.as_deref().unwrap_or("-")
            );
            println!("Modelo:      {}", info.model.as_deref().unwrap_or("-"));
            println!(
                "Serie:       {}",
                info.serial_number.as_deref().unwrap_or("-")
            );
            println!(
                "Firmware:    {}",
                info.firmware_version.as_deref().unwrap_or("-")
            );
            println!(
                "Hardware:    {}",
                info.hardware_version.as_deref().unwrap_or("-")
            );
            println!("MAC:         {}", info.mac_address.as_deref().unwrap_or("-"));
            if let Some(n) = &info.channel_num {
                println!("Canales:     {n}");
            }
        }
        Command::Channels => {
            let client = connect(&cli)?;
            let channels = client.channels().context("no se pudo listar los canales")?;
            println!("--- Canales de vídeo ---");
            println!("{:<6} {:<24} {:<8} {}", "ID", "NOMBRE", "ACTIVO", "RESOLUCIÓN");
            for c in &channels {
                println!(
                    "{:<6} {:<24} {:<8} {}",
                    c.id,
                    c.name.as_deref().unwrap_or("-"),
                    if c.enabled { "sí" } else { "no" },
                    c.resolution.as_deref().unwrap_or("-")
                );
            }
            println!("{} canal(es)", channels.len());

            // Las cámaras IP no aparecen en la lista anterior: van en canales
            // aparte (9, 10…) gestionados por el propio NVR.
            match client.ip_channels() {
                Ok(ips) if !ips.is_empty() => {
                    println!("\n--- Cámaras IP (InputProxy) ---");
                    println!("{:<6} {:<24} {:<16} {}", "ID", "NOMBRE", "IP", "STREAM RTSP");
                    for c in &ips {
                        let stream = c
                            .stream_id(false)
                            .map(|s| format!("/Streaming/Channels/{s}"))
                            .unwrap_or_default();
                        println!(
                            "{:<6} {:<24} {:<16} {}",
                            c.id,
                            c.name.as_deref().unwrap_or("-"),
                            c.ip.as_deref().unwrap_or("-"),
                            stream
                        );
                    }
                    println!("{} cámara(s) IP", ips.len());
                }
                Ok(_) => {}
                Err(e) => println!("\n(cámaras IP no disponibles: {e})"),
            }
        }
        Command::StreamUrl {
            channel,
            stream,
            style,
            with_credentials,
            rtsp_port,
        } => {
            let password = cli
                .password
                .clone()
                .or_else(|| std::env::var("IVMS_PASSWORD").ok());
            let creds = if *with_credentials {
                Some((
                    cli.user.as_str(),
                    password.as_deref().context("falta la contraseña (usa IVMS_PASSWORD)")?,
                ))
            } else {
                None
            };
            let host = cli
                .host
                .as_deref()
                .context("falta --host (o la variable IVMS_HOST)")?;
            println!(
                "{}",
                live_url(
                    host,
                    *rtsp_port,
                    *channel,
                    (*stream).into(),
                    (*style).into(),
                    creds
                )
            );
        }
        Command::PtZ {
            channel,
            pan,
            tilt,
            zoom,
            seconds,
        } => {
            let client = connect(&cli)?;
            // ISAPI espera -100..100 en continuousmove.
            let scale = |v: f64| (v.clamp(-1.0, 1.0) * 100.0).round() as i32;
            client
                .ptz_move(*channel, scale(*pan), scale(*tilt), scale(*zoom))
                .context("fallo al iniciar el movimiento PTZ")?;
            println!(
                "PTZ en movimiento (pan={pan}, tilt={tilt}, zoom={zoom}) durante {seconds}s…"
            );
            std::thread::sleep(std::time::Duration::from_secs_f64(seconds.max(0.0)));
            client.ptz_stop(*channel).context("fallo al detener PTZ")?;
            println!("PTZ detenido.");
        }
        Command::Probe { channel } => {
            let client = connect(&cli)?;
            println!("Conectando a {} …", client.base_url());
            match client.device_info() {
                Ok(info) => {
                    println!(
                        "✔ deviceInfo: {} ({}) serie {}",
                        info.device_name.as_deref().unwrap_or("?"),
                        info.model.as_deref().unwrap_or("?"),
                        info.serial_number.as_deref().unwrap_or("?")
                    );
                }
                Err(e) => {
                    println!("✘ deviceInfo: {e:#}");
                    bail!("el equipo no respondió correctamente");
                }
            }
            match client.channels() {
                Ok(list) => {
                    println!("✔ canales: {}", list.len());
                    for c in list.iter().take(5) {
                        println!(
                            "   - {} {}",
                            c.id,
                            c.name.as_deref().unwrap_or("")
                        );
                    }
                }
                Err(e) => println!("✘ canales: {e:#}"),
            }
            let host = cli.host.as_deref().unwrap_or("");
            println!(
                "✔ ejemplo: {}",
                live_url(
                    host,
                    554,
                    *channel,
                    StreamType::Main,
                    RtspStyle::Isapi,
                    None
                )
            );
        }
    }
    Ok(())
}
