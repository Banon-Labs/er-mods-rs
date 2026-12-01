//! Boot/loading-screen frame rasterizer + save-picker overlay host (product side). The portrait
//! capture pipeline lives in `er-loading-portrait-core`, the release fade's D3D12 draw in
//! `er-cover-fade`.

use super::*;

// Shared imports for the modules below: the swapchain they composite onto and its backbuffer.
use windows::Win32::Graphics::Direct3D12::ID3D12Resource;
use windows::Win32::Graphics::Dxgi::IDXGISwapChain3;
use windows::core::Interface;

mod boot_progress;
pub(crate) use boot_progress::*;

mod save_picker_overlay;
pub(crate) use save_picker_overlay::*;
