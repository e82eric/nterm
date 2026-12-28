//! The GPU context threaded through the UI. Terminal code receives it to
//! create panes and show their frames; only the app and painter use wgpu.
pub(crate) use crate::gpu::context::{Context, Frame};
