//! Smart GPU adapter selection policy (`PreferDiscrete` -> `IntegratedGpu` fallback)
//! and hardware adapter summaries built on Rune's native selector APIs.

use rune::wgpu::{Backend, PowerPreference};
use rune::{AdapterInfo, DeviceType};
use winflow_core::GpuPreference;

/// Compact UI summary of a detected hardware GPU adapter.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct GpuDeviceSummary {
    pub name: String,
    pub device_type: DeviceType,
    pub backend: Backend,
}

impl GpuDeviceSummary {
    pub(crate) fn from_info(info: &AdapterInfo) -> Self {
        Self {
            name: info.name.clone(),
            device_type: info.device_type,
            backend: info.backend,
        }
    }

    pub(crate) fn class_label(&self) -> &'static str {
        match self.device_type {
            DeviceType::DiscreteGpu => "Dedicated",
            DeviceType::IntegratedGpu => "Integrated",
            DeviceType::VirtualGpu => "Virtual",
            DeviceType::Cpu => "Software",
            DeviceType::Other => "Hardware",
        }
    }
}

/// Applies Win-Flow's startup or updated [`GpuPreference`] process-wide before surface creation.
pub(crate) fn apply_gpu_preference(preference: GpuPreference) {
    match preference {
        GpuPreference::PreferDiscrete => {
            rune::set_gpu_power_preference(PowerPreference::HighPerformance);
            rune::set_gpu_adapter_selector(|adapters| {
                select_adapter_index(adapters, GpuPreference::PreferDiscrete)
            });
        }
        GpuPreference::PreferIntegrated => {
            rune::set_gpu_power_preference(PowerPreference::LowPower);
            rune::set_gpu_adapter_selector(|adapters| {
                select_adapter_index(adapters, GpuPreference::PreferIntegrated)
            });
        }
        GpuPreference::PrimaryDisplay => {
            rune::clear_gpu_adapter_selector();
            rune::set_gpu_power_preference(PowerPreference::None);
        }
    }
}

/// Enumerates hardware GPU adapters visible on this machine (excluding software rasterizers).
pub(crate) fn collect_hardware_gpus() -> Vec<GpuDeviceSummary> {
    rune::gpu_adapters()
        .iter()
        .filter(|info| !is_software_adapter(info))
        .map(GpuDeviceSummary::from_info)
        .collect()
}

/// Pure, deterministic adapter index selector ranking native hardware backends ahead of GL and
/// matching [`GpuPreference`]. Returns `None` when deferring to Rune's primary-display picker
/// or when no non-CPU adapter exists.
pub(crate) fn select_adapter_index(
    adapters: &[AdapterInfo],
    preference: GpuPreference,
) -> Option<usize> {
    if preference == GpuPreference::PrimaryDisplay {
        return None;
    }

    adapters
        .iter()
        .enumerate()
        .filter(|(_, info)| !is_software_adapter(info))
        .min_by_key(|(idx, info)| rank_key(info, preference, *idx))
        .map(|(idx, _)| idx)
}

fn rank_key(info: &AdapterInfo, preference: GpuPreference, index: usize) -> (u8, u8, usize) {
    let backend = match info.backend {
        Backend::Dx12 | Backend::Vulkan | Backend::Metal | Backend::BrowserWebGpu => 0,
        Backend::Gl => 1,
        Backend::Noop => 2,
    };

    let device = match preference {
        GpuPreference::PreferDiscrete => match info.device_type {
            DeviceType::DiscreteGpu => 0,
            DeviceType::IntegratedGpu => 1,
            DeviceType::VirtualGpu => 2,
            DeviceType::Other => 3,
            DeviceType::Cpu => 4,
        },
        GpuPreference::PreferIntegrated => match info.device_type {
            DeviceType::IntegratedGpu => 0,
            DeviceType::DiscreteGpu => 1,
            DeviceType::VirtualGpu => 2,
            DeviceType::Other => 3,
            DeviceType::Cpu => 4,
        },
        GpuPreference::PrimaryDisplay => 0,
    };

    (backend, device, index)
}

fn is_software_adapter(info: &AdapterInfo) -> bool {
    if info.device_type == DeviceType::Cpu {
        return true;
    }
    let lower = info.name.to_ascii_lowercase();
    lower.contains("microsoft basic render driver")
        || lower.contains("llvmpipe")
        || lower.contains("lavapipe")
        || lower.contains("swiftshader")
        || lower.contains("softpipe")
        || lower.contains("swrast")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fake_adapter(name: &str, device_type: DeviceType, backend: Backend) -> AdapterInfo {
        let mut info = AdapterInfo::new(device_type, backend);
        info.name = name.to_owned();
        info
    }

    #[test]
    fn hybrid_laptop_prefers_discrete_over_integrated() {
        let adapters = vec![
            fake_adapter("AMD Radeon(TM) Graphics", DeviceType::IntegratedGpu, Backend::Dx12),
            fake_adapter("NVIDIA GeForce GTX 1650", DeviceType::DiscreteGpu, Backend::Dx12),
            fake_adapter("Microsoft Basic Render Driver", DeviceType::Cpu, Backend::Dx12),
        ];
        assert_eq!(select_adapter_index(&adapters, GpuPreference::PreferDiscrete), Some(1));
        assert_eq!(
            select_adapter_index(&adapters, GpuPreference::PreferIntegrated),
            Some(0)
        );
        assert_eq!(select_adapter_index(&adapters, GpuPreference::PrimaryDisplay), None);
    }

    #[test]
    fn integrated_only_system_uses_integrated_and_ignores_software_warp() {
        let adapters = vec![
            fake_adapter("Intel(R) Iris(R) Xe Graphics", DeviceType::IntegratedGpu, Backend::Dx12),
            fake_adapter("Microsoft Basic Render Driver", DeviceType::Cpu, Backend::Dx12),
        ];
        assert_eq!(select_adapter_index(&adapters, GpuPreference::PreferDiscrete), Some(0));

        let warp_only = vec![fake_adapter(
            "Microsoft Basic Render Driver",
            DeviceType::Other,
            Backend::Dx12,
        )];
        assert_eq!(select_adapter_index(&warp_only, GpuPreference::PreferDiscrete), None);
    }

    #[test]
    fn native_dx12_outranks_gl_when_multiple_backends_present() {
        let adapters = vec![
            fake_adapter("NVIDIA GeForce GTX 1650", DeviceType::DiscreteGpu, Backend::Gl),
            fake_adapter("NVIDIA GeForce GTX 1650", DeviceType::DiscreteGpu, Backend::Dx12),
        ];
        assert_eq!(select_adapter_index(&adapters, GpuPreference::PreferDiscrete), Some(1));
    }
}
