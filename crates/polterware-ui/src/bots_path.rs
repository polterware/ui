//! Which rasterizer a live bot takes.
//!
//! Live bots draw through [`crate::bots_gpu::paint_bot_gpu`] when the `gpu-bots` feature is on,
//! the window supports custom shaders, and the avatar is on the card path; otherwise they
//! rasterize the frame on the CPU and paint it as an image. This switch only exists so a
//! measurement can hold the window and the avatar constant and compare the two paths in one
//! build: with it set, live bots take the CPU path even where the GPU path is available.
//! Nothing in an app sets it; `examples/bots_load` sets it from `BOTS_PATH=cpu`.

use std::sync::atomic::{AtomicBool, Ordering};

/// Whether the CPU path was forced, process-wide. Off by default.
static FORCE_CPU: AtomicBool = AtomicBool::new(false);

/// Forces live bots onto the CPU image path, or lets them take the GPU path again.
pub fn force_cpu_path(force: bool) {
    FORCE_CPU.store(force, Ordering::Relaxed);
}

/// Whether a live bot must rasterize on the CPU whatever the window and the avatar allow.
pub(crate) fn cpu_path_forced() -> bool {
    FORCE_CPU.load(Ordering::Relaxed)
}
