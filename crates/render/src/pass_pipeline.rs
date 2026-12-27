//! Pipelines of the effect passes of a scene, compiled several at a time.
//!
//! Turning a shader into the machine's own form takes most of a heavy scene's load, one after the
//! other on one core. The passes are set up as before and only remember how to build their
//! pipeline; a [`Compiler`] builds them on a few threads while the load goes on.

use std::num::NonZeroUsize;
use std::ops::Deref;
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::thread::JoinHandle;

/// Four take most of what there is to gain. Eight were hardly faster and, in the heaviest scene
/// measured, used 130 MB more while loading.
const MAX_THREADS: usize = 4;

/// A pipeline, and why the device refused it if it did.
pub(crate) type Built = (wgpu::RenderPipeline, Option<String>);

type Job = Box<dyn FnOnce() -> Built + Send>;

/// A pipeline that is built the first time anything asks for it, from whichever thread.
#[derive(Clone)]
pub(crate) struct PassPipeline(Arc<Slot>);

struct Slot {
    built: OnceLock<Built>,
    job: Mutex<Option<Job>>,
}

impl PassPipeline {
    pub(crate) fn new(job: impl FnOnce() -> Built + Send + 'static) -> Self {
        Self(Arc::new(Slot {
            built: OnceLock::new(),
            job: Mutex::new(Some(Box::new(job))),
        }))
    }

    fn built(&self) -> &Built {
        self.0.built.get_or_init(|| {
            let job = self.0.job.lock().unwrap_or_else(PoisonError::into_inner);
            let mut job = job;
            // Only a job that panicked is gone without a result, and that panic ends the load.
            let job = job.take().expect("a job for a pipeline that is not built");
            job()
        })
    }

    /// Why the device refused the pipeline, building it first if nothing did yet.
    pub(crate) fn refusal(&self) -> Option<&str> {
        self.built().1.as_deref()
    }
}

impl Deref for PassPipeline {
    type Target = wgpu::RenderPipeline;

    fn deref(&self) -> &Self::Target {
        &self.built().0
    }
}

/// Builds pipelines on other threads while the load goes on decoding pictures and reading models,
/// so that most of the compiling is done by the time the scene is set up.
pub(crate) struct Compiler {
    queue: Option<Sender<PassPipeline>>,
    workers: Vec<JoinHandle<()>>,
}

impl Compiler {
    pub(crate) fn start() -> Self {
        // The loading thread is the fourth, and compiles too once it has nothing else to do.
        let threads = std::thread::available_parallelism()
            .map_or(1, NonZeroUsize::get)
            .min(MAX_THREADS)
            .saturating_sub(1);
        let (queue, waiting) = mpsc::channel::<PassPipeline>();
        let waiting = Arc::new(Mutex::new(waiting));
        let workers = (0..threads)
            .map(|_| {
                let waiting = Arc::clone(&waiting);
                std::thread::spawn(move || {
                    loop {
                        // The lock is let go before the compiling starts.
                        let next = waiting
                            .lock()
                            .unwrap_or_else(PoisonError::into_inner)
                            .recv();
                        let Ok(pipeline) = next else { break };
                        pipeline.built();
                    }
                })
            })
            .collect();
        Self {
            queue: Some(queue),
            workers,
        }
    }

    /// Has a thread build `pipeline` when one is free.
    pub(crate) fn add(&self, pipeline: &PassPipeline) {
        if let Some(queue) = &self.queue {
            // Without workers nothing takes it, and `finish` builds it.
            let _ = queue.send(pipeline.clone());
        }
    }

    /// Returns when every one of `pipelines` is built.
    pub(crate) fn finish(&mut self, pipelines: &[&PassPipeline]) {
        // From the last one back: the workers come from the front.
        for pipeline in pipelines.iter().rev() {
            pipeline.built();
        }
        self.stop();
    }

    fn stop(&mut self) {
        self.queue = None;
        for worker in self.workers.drain(..) {
            // A panic while compiling is raised again, as if it had happened here.
            if let Err(panic) = worker.join()
                && !std::thread::panicking()
            {
                std::panic::resume_unwind(panic);
            }
        }
    }
}

impl Drop for Compiler {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(all(test, windows))]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;

    const SHADER: &str = "
        @vertex fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
            return vec4(f32(i), 0.0, 0.0, 1.0);
        }
        @fragment fn fs() -> @location(0) vec4<f32> {
            return vec4(1.0);
        }";

    fn job(device: &wgpu::Device, entry: &'static str, runs: &Arc<AtomicUsize>) -> PassPipeline {
        let (device, runs) = (device.clone(), Arc::clone(runs));
        PassPipeline::new(move || {
            runs.fetch_add(1, Ordering::Relaxed);
            let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
            let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: None,
                source: wgpu::ShaderSource::Wgsl(SHADER.into()),
            });
            let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: None,
                layout: None,
                vertex: wgpu::VertexState {
                    module: &module,
                    entry_point: Some("vs"),
                    buffers: &[],
                    compilation_options: Default::default(),
                },
                fragment: Some(wgpu::FragmentState {
                    module: &module,
                    entry_point: Some(entry),
                    targets: &[Some(wgpu::TextureFormat::Rgba8Unorm.into())],
                    compilation_options: Default::default(),
                }),
                primitive: Default::default(),
                depth_stencil: None,
                multisample: Default::default(),
                multiview_mask: None,
                cache: None,
            });
            let refusal = pollster::block_on(scope.pop()).map(|err| err.to_string());
            (pipeline, refusal)
        })
    }

    #[test]
    fn each_pipeline_is_built_once_and_a_refused_one_says_so() {
        let mut instance = wgpu::InstanceDescriptor::new_without_display_handle();
        instance.backends = wgpu::Backends::DX12;
        let instance = wgpu::Instance::new(instance);
        // The software adapter of Windows: it is on every machine.
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            force_fallback_adapter: true,
            ..Default::default()
        }))
        .expect("software adapter");
        let (device, _queue) =
            pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default()))
                .expect("device");

        let runs = Arc::new(AtomicUsize::new(0));
        let good: Vec<PassPipeline> = (0..9).map(|_| job(&device, "fs", &runs)).collect();
        let bad = job(&device, "missing", &runs);
        let all: Vec<&PassPipeline> = good.iter().chain([&bad]).collect();
        let mut compiler = Compiler::start();
        all.iter().for_each(|pipeline| compiler.add(pipeline));
        compiler.finish(&all);
        assert_eq!(runs.load(Ordering::Relaxed), 10);
        assert!(good.iter().all(|pipeline| pipeline.refusal().is_none()));
        assert!(bad.refusal().is_some());
        // Asking again, or through another handle, builds nothing.
        Compiler::start().finish(&all);
        let _: &wgpu::RenderPipeline = &good[0].clone();
        assert_eq!(runs.load(Ordering::Relaxed), 10);
    }
}
