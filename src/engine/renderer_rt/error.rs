//! Error type for the offline ray-tracing renderer.

#[derive(Debug, thiserror::Error)]
pub enum RenderRtError {
    #[error("GPU device unavailable: {0}")]
    Device(String),

    #[error("invalid render resolution {0}x{1}")]
    InvalidResolution(u32, u32),

    #[error("invalid scene data: {0}")]
    InvalidScene(String),

    #[error("shader compilation failed: {0}")]
    Shader(String),

    #[error("render cancelled")]
    Cancelled,

    #[error("GPU readback failed: {0}")]
    Readback(String),
}
