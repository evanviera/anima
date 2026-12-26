//! How much memory there is, and what it is used for.

use eframe::wgpu;

const MB: usize = 1 << 20;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Budget {
    /// Pixels that are ready for use. All others are kept packed.
    pub pixels: usize,
    /// Drawings on the graphics card.
    pub tiles: usize,
    /// Frames on the graphics card, for playing them again.
    pub frames: usize,
}

impl Budget {
    /// `own` if the graphics card has memory of its own, which is hard to
    /// find out about and often less.
    pub fn new(total: usize, own: bool) -> Budget {
        let most = if own { 1536 * MB } else { 4096 * MB };
        Budget {
            pixels: (total / 4).clamp(1024 * MB, 16384 * MB),
            tiles: (total / 16).clamp(512 * MB, most),
            frames: (total / 10).clamp(512 * MB, most),
        }
    }

    pub fn of(info: &wgpu::AdapterInfo) -> Budget {
        Budget::new(total().unwrap_or(8192 * MB), info.device_type == wgpu::DeviceType::DiscreteGpu)
    }
}

/// Bytes of memory in this computer.
#[cfg(target_os = "macos")]
fn total() -> Option<usize> {
    usize::try_from(objc2_foundation::NSProcessInfo::processInfo().physicalMemory()).ok()
}

/// Bytes of memory in this computer.
#[cfg(windows)]
fn total() -> Option<usize> {
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    let mut m = MEMORYSTATUSEX { dwLength: size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
    // SAFETY: it gets the structure it asks for, with its size.
    let ok = unsafe { GlobalMemoryStatusEx(&mut m) };
    (ok != 0).then_some(m.ullTotalPhys as usize)
}

/// Bytes of memory in this computer.
#[cfg(all(unix, not(target_os = "macos")))]
fn total() -> Option<usize> {
    let all = std::fs::read_to_string("/proc/meminfo").ok()?;
    let line = all.lines().find(|l| l.starts_with("MemTotal:"))?;
    line.split_whitespace().nth(1)?.parse::<usize>().ok().map(|kb| kb * 1024)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn budgets_leave_room_for_others() {
        for gb in [4, 8, 16, 64] {
            for own in [false, true] {
                let b = Budget::new(gb * 1024 * MB, own);
                assert!(b.pixels + b.tiles + b.frames <= gb * 1024 * MB / 2 + 512 * MB, "{gb} GB: {b:?}");
            }
        }
        assert!(total().is_some_and(|t| t > 256 * MB), "{:?}", total());
    }
}
