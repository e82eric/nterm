//! The GPU context threaded through the UI. Terminal code receives it to
//! create panes and release their frames; only the app and painter use wgpu.
pub(crate) use crate::gpu::bridge::Context;
