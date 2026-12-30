//! GPU surfaces, device-loss recovery and display targets for scenes and Live2D.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use frame_desktop_host::{DesktopHost, HostFrameEvents, WallpaperWindow};
use frame_render::{
    GpuContext, GpuContextConfig, ImageSurface, RenderError, SceneMonitorSurface, wgpu,
};
use frame_scene::AppSettings;

use super::span::{DrawInto, Shared, draw_due};

/// Where a scene wallpaper lives and how it is drawn.
pub(super) struct SceneSetup<'a> {
    pub(super) path: &'a Path,
    /// The path as given, which is the key of this wallpaper's saved settings.
    pub(super) settings_path: &'a Path,
    pub(super) we_assets: Option<PathBuf>,
    pub(super) settings: &'a AppSettings,
    pub(super) fps: u32,
}

/// One monitor of a scene wallpaper.
pub(super) struct SceneTarget {
    surface: SceneMonitorSurface,
    pub(super) drawn: bool,
}

/// What one frame of a GPU runner draws with; rebuilt whole after a device loss.
pub(super) struct GpuBundle<R> {
    // Fields drop in order: the canvas, the surfaces and the renderer go before the device.
    /// One picture for every display (span, or clone with displays of one shape).
    pub(super) shared: Option<Shared>,
    share: ShareMode,
    pub(super) targets: HashMap<String, SceneTarget>,
    pub(super) renderer: R,
    pub(super) gpu: GpuContext,
}

/// How a GPU runner may share one picture between its displays.
#[derive(Clone, Copy)]
pub(super) struct ShareMode {
    pub(super) span: bool,
    /// The content is drawn at its own pixel size, so clone mode needs displays of one size.
    pub(super) unscaled: bool,
}

impl<R> GpuBundle<R> {
    pub(super) fn new(
        gpu: GpuContext,
        targets: HashMap<String, SceneTarget>,
        renderer: R,
        host: &DesktopHost,
        share: ShareMode,
    ) -> Result<Self, String> {
        let mut shared = None;
        Shared::sync(
            &mut shared,
            &gpu,
            target_format(&targets)?,
            host,
            share.span,
            share.unscaled,
        );
        Ok(Self {
            shared,
            share,
            targets,
            renderer,
            gpu,
        })
    }

    /// The same surfaces and device with another renderer, made by `make` from the old one.
    pub(super) fn with_renderer<S>(self, make: impl FnOnce(&GpuContext, R) -> S) -> GpuBundle<S> {
        let Self {
            shared,
            share,
            targets,
            renderer,
            gpu,
        } = self;
        GpuBundle {
            renderer: make(&gpu, renderer),
            shared,
            share,
            targets,
            gpu,
        }
    }

    /// Follows display changes: the surfaces, and the shared picture.
    pub(super) fn sync(
        &mut self,
        host: &DesktopHost,
        events: &HostFrameEvents,
    ) -> Result<(), String> {
        let diff = &events.topology_diff;
        if diff.added.is_empty() && diff.updated.is_empty() && diff.removed.is_empty() {
            return Ok(());
        }
        sync_targets(&self.gpu, host, events, &mut self.targets)?;
        if let Ok(format) = target_format(&self.targets)
            && Shared::sync(
                &mut self.shared,
                &self.gpu,
                format,
                host,
                self.share.span,
                self.share.unscaled,
            )
        {
            // Every display shows another part of the picture now.
            for target in self.targets.values_mut() {
                target.drawn = false;
            }
        }
        Ok(())
    }

    /// Draws the displays that `due` accepts, through the shared picture when there is one.
    pub(super) fn draw(
        &mut self,
        due: impl Fn(&str, &SceneTarget) -> bool,
        draw: impl FnMut(&mut R, &GpuContext, DrawInto<'_>) -> Result<(), RenderError>,
    ) -> Result<bool, String> {
        let Self {
            shared,
            targets,
            renderer,
            gpu,
            ..
        } = self;
        let due: Vec<_> = targets
            .iter_mut()
            .filter(|(name, t)| due(name, t))
            .map(|(name, t)| (name, &mut t.surface, &mut t.drawn))
            .collect();
        let any = !due.is_empty();
        let mut draw = draw;
        draw_due(gpu, shared.as_ref(), due, |into| draw(renderer, gpu, into))?;
        Ok(any)
    }

    /// `0..1` of display `name` as `0..1` of what the renderer draws.
    pub(super) fn map(&self, name: &str, local: (f32, f32)) -> (f32, f32) {
        Shared::map(self.shared.as_ref(), name, local)
    }
}

/// Rebuilds allowed within [`REBUILD_WINDOW`] before a worker gives up after device losses.
const MAX_REBUILDS: usize = 3;
const REBUILD_WINDOW: Duration = Duration::from_secs(60);
const DEVICE_LOST: &str = "GPU device lost";

/// Counts recent rebuilds after GPU device losses.
#[derive(Default)]
pub(super) struct RebuildBudget {
    times: std::collections::VecDeque<Instant>,
}

impl RebuildBudget {
    /// Records a rebuild at `now` unless [`MAX_REBUILDS`] happened within the window.
    fn allow(&mut self, now: Instant) -> bool {
        while self
            .times
            .front()
            .is_some_and(|&t| now.saturating_duration_since(t) >= REBUILD_WINDOW)
        {
            self.times.pop_front();
        }
        if self.times.len() >= MAX_REBUILDS {
            return false;
        }
        self.times.push_back(now);
        true
    }
}

/// Replaces the bundle in `slot` after a device loss. The old bundle is dropped before the new
/// one is built. Returns whether it was rebuilt; an error once the budget is spent or a rebuild
/// fails.
pub(super) fn recover<B>(
    slot: &mut Option<B>,
    is_lost: impl Fn(&B) -> bool,
    rebuild: impl FnOnce() -> Result<B, String>,
    budget: &mut RebuildBudget,
    now: Instant,
) -> Result<bool, String> {
    let Some(bundle) = slot.as_ref() else {
        return Err(DEVICE_LOST.to_string());
    };
    if !is_lost(bundle) {
        return Ok(false);
    }
    if !budget.allow(now) {
        return Err(DEVICE_LOST.to_string());
    }
    println!("{DEVICE_LOST}; rebuilding the renderer.");
    *slot = None;
    *slot = Some(rebuild()?);
    Ok(true)
}

/// The bundle of a GPU runner after [`recover`].
pub(super) fn current<B>(slot: &mut Option<B>) -> Result<&mut B, String> {
    slot.as_mut().ok_or_else(|| DEVICE_LOST.to_string())
}

/// Displays whose old Metal layer still shows the last frame of a dropped bundle. Each `wgpu`
/// surface adds a layer that is never taken away, so after a rebuild the old one is removed once
/// the new surface has drawn (see `WallpaperWindow::drop_stale_metal_layers`).
#[derive(Default)]
pub(super) struct StaleLayers(HashSet<String>);

impl StaleLayers {
    /// Records the displays of a freshly built bundle.
    pub(super) fn mark(&mut self, names: impl IntoIterator<Item = String>) {
        self.0.extend(names);
    }

    /// Returns and forgets the displays whose new surface has drawn (`Some(true)`); forgets the
    /// displays that are gone (`None`) and keeps those not drawn yet (`Some(false)`).
    fn take_ready(&mut self, drawn: impl Fn(&str) -> Option<bool>) -> Vec<String> {
        let mut ready = Vec::new();
        self.0.retain(|name| match drawn(name) {
            Some(true) => {
                ready.push(name.clone());
                false
            }
            Some(false) => true,
            None => false,
        });
        ready
    }

    /// Removes the old Metal layers of the displays whose new surface has drawn.
    pub(super) fn sweep(&mut self, host: &DesktopHost, drawn: impl Fn(&str) -> Option<bool>) {
        if self.0.is_empty() {
            return;
        }
        for name in self.take_ready(drawn) {
            if let Some(window) = find(host, &name) {
                window.drop_stale_metal_layers();
            }
        }
    }
}

/// One GPU context and a surface per monitor, for the runners that redraw every frame.
pub(super) fn scene_targets(
    host: &DesktopHost,
) -> Result<(GpuContext, HashMap<String, SceneTarget>), String> {
    let config = GpuContextConfig::default();
    let instance = GpuContext::create_instance(config);
    let mut raw = Vec::new();
    for window in host.windows() {
        let bounds = window.monitor().bounds;
        raw.push((
            window.monitor().device_name.clone(),
            create_surface(&instance, window)?,
            (bounds.width().max(1), bounds.height().max(1)),
        ));
    }
    let first = raw.first().map(|(_, surface, _)| surface);
    let gpu = GpuContext::new(instance, first, config).map_err(|e| e.to_string())?;

    let mut targets = HashMap::new();
    for (name, surface, (width, height)) in raw {
        targets.insert(name, scene_target(&gpu, surface, width, height)?);
    }
    Ok((gpu, targets))
}

pub(super) fn target_format(
    targets: &HashMap<String, SceneTarget>,
) -> Result<wgpu::TextureFormat, String> {
    targets
        .values()
        .next()
        .map(|t| t.surface.format())
        .ok_or_else(|| "no monitor surface".to_string())
}

/// Follows display changes.
fn sync_targets(
    gpu: &GpuContext,
    host: &DesktopHost,
    events: &HostFrameEvents,
    targets: &mut HashMap<String, SceneTarget>,
) -> Result<(), String> {
    for name in &events.topology_diff.removed {
        targets.remove(name);
    }
    for monitor in &events.topology_diff.updated {
        if let Some(target) = targets.get_mut(&monitor.device_name) {
            let bounds = monitor.bounds;
            if let Err(err) = target.surface.resize(gpu, bounds.width(), bounds.height()) {
                tracing::warn!("cannot resize the scene on {}: {err}", monitor.device_name);
            }
            target.drawn = false;
        }
    }
    for monitor in &events.topology_diff.added {
        if let Some(window) = find(host, &monitor.device_name) {
            let surface = create_surface(gpu.instance(), window)?;
            let bounds = window.monitor().bounds;
            let target = scene_target(gpu, surface, bounds.width(), bounds.height())?;
            targets.insert(monitor.device_name.clone(), target);
        }
    }
    Ok(())
}

fn scene_target(
    gpu: &GpuContext,
    surface: wgpu::Surface<'static>,
    width: u32,
    height: u32,
) -> Result<SceneTarget, String> {
    let surface = SceneMonitorSurface::new(
        gpu,
        frame_render::WallpaperTarget::Native(surface),
        width,
        height,
    )
    .map_err(|e| e.to_string())?;
    Ok(SceneTarget {
        surface,
        drawn: false,
    })
}

pub(super) fn find<'a>(host: &'a DesktopHost, name: &str) -> Option<&'a WallpaperWindow> {
    host.windows()
        .iter()
        .find(|w| w.monitor().device_name == name)
}

pub(super) fn create_surface(
    instance: &wgpu::Instance,
    window: &WallpaperWindow,
) -> Result<wgpu::Surface<'static>, String> {
    // SAFETY: the host owns the window and outlives every surface (see `cmd_run_image`); removed
    // windows stay alive until the next `poll_events`, after their surface has been dropped.
    unsafe { GpuContext::create_surface_for_window(instance, window) }.map_err(|e| e.to_string())
}

pub(super) fn configure(
    gpu: &GpuContext,
    surface: wgpu::Surface<'static>,
    window: &WallpaperWindow,
) -> Result<ImageSurface, String> {
    let bounds = window.monitor().bounds;
    ImageSurface::new(gpu, surface, bounds.width(), bounds.height()).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    struct FakeBundle {
        lost: bool,
        generation: u32,
    }

    #[test]
    fn a_lost_device_is_rebuilt_until_the_budget_is_spent() {
        let mut budget = RebuildBudget::default();
        let mut slot = Some(FakeBundle {
            lost: false,
            generation: 0,
        });
        let start = Instant::now();
        let mut built = 0;
        let mut step = |slot: &mut Option<FakeBundle>, budget: &mut RebuildBudget, secs| {
            recover(
                slot,
                |b| b.lost,
                || {
                    built += 1;
                    Ok(FakeBundle {
                        lost: false,
                        generation: built,
                    })
                },
                budget,
                start + Duration::from_secs(secs),
            )
        };
        // Nothing happens while the device is fine.
        assert_eq!(step(&mut slot, &mut budget, 0), Ok(false));
        for (secs, generation) in [(1, 1), (2, 2), (3, 3)] {
            slot.as_mut().unwrap().lost = true;
            assert_eq!(step(&mut slot, &mut budget, secs), Ok(true));
            assert_eq!(slot.as_ref().unwrap().generation, generation);
        }
        // A fourth loss inside the window gives up.
        slot.as_mut().unwrap().lost = true;
        assert!(step(&mut slot, &mut budget, 4).is_err());
    }

    #[test]
    fn old_rebuilds_leave_the_budget() {
        let mut budget = RebuildBudget::default();
        let start = Instant::now();
        for secs in 0..3 {
            assert!(budget.allow(start + Duration::from_secs(secs)));
        }
        assert!(!budget.allow(start + Duration::from_secs(10)));
        assert!(budget.allow(start + REBUILD_WINDOW + Duration::from_secs(1)));
    }

    #[test]
    fn a_failed_rebuild_is_an_error() {
        let mut slot = Some(FakeBundle {
            lost: true,
            generation: 0,
        });
        let result = recover(
            &mut slot,
            |b| b.lost,
            || Err("no adapter".to_string()),
            &mut RebuildBudget::default(),
            Instant::now(),
        );
        assert_eq!(result, Err("no adapter".to_string()));
        assert!(slot.is_none());
    }

    #[test]
    fn stale_layers_wait_for_the_new_surface_to_draw() {
        let mut stale = StaleLayers::default();
        stale.mark(["a".to_string()]);
        assert!(stale.take_ready(|_| Some(false)).is_empty());
        assert_eq!(stale.take_ready(|_| Some(true)), vec!["a".to_string()]);
        // Swept once only.
        assert!(stale.take_ready(|_| Some(true)).is_empty());
    }

    #[test]
    fn stale_layers_forget_removed_displays() {
        let mut stale = StaleLayers::default();
        stale.mark(["gone".to_string(), "kept".to_string()]);
        let ready = stale.take_ready(|name| (name == "kept").then_some(false));
        assert!(ready.is_empty());
        assert_eq!(stale.take_ready(|_| Some(true)), vec!["kept".to_string()]);
    }
}
