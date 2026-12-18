use thiserror::Error;

/// Errores del cliente ISAPI.
#[derive(Debug, Error)]
pub enum IvmsError {
    /// Fallo de red o TLS al hablar con el equipo.
    #[error("error de red: {0}")]
    Http(#[from] reqwest::Error),

    /// El equipo devolvió un código HTTP inesperado.
    #[error("el equipo respondió HTTP {status} en {path}: {body}")]
    Status {
        status: u16,
        path: String,
        body: String,
    },

    /// El equipo no aceptó las credenciales (401 tras enviar Digest).
    #[error("autenticación rechazada por el equipo (verifique usuario/contraseña)")]
    AuthRejected,

    /// El equipo bloqueó la cuenta tras varios intentos fallidos.
    #[error("cuenta bloqueada por el equipo{}", seconds.as_ref().map(|s| format!(" (quedan {s} s)")).unwrap_or_default())]
    AccountLocked { seconds: Option<String> },

    /// El equipo no ofreció un reto `WWW-Authenticate` que supiéramos usar.
    #[error("el equipo no ofrece autenticación HTTP Digest soportada")]
    UnsupportedAuth,

    /// La respuesta no pudo interpretarse.
    #[error("respuesta no interpretable de {path}: {detail}")]
    Parse { path: String, detail: String },

    /// Fallo leyendo el flujo de datos del equipo (descarga de grabaciones).
    #[error("error leyendo el flujo del equipo: {0}")]
    Io(#[from] std::io::Error),

    /// Uso incorrecto de la librería.
    #[error("parámetro inválido: {0}")]
    InvalidArgument(String),
}

pub type Result<T> = std::result::Result<T, IvmsError>;
