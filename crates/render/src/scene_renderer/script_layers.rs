//! What scripts add to a scene: the order they put layers in, models with vertices of their own,
//! and the values they keep between runs.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use frame_script::{ScriptModelData, ScriptModelShape, ScriptVertexPart};

use super::*;

/// How long the scene waits before it writes the stored values again. A script may change them in
/// every frame.
const STORAGE_INTERVAL: Duration = Duration::from_secs(1);

/// A layer in the draw order.
#[derive(Debug, Clone, PartialEq, Eq)]
enum OrderedLayer {
    /// Index of an object of the scene.
    Object(usize),
    /// Name of a layer that a script created.
    Created(String),
}

/// What to draw next.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum DrawSlot {
    /// Index of a node.
    Node(usize),
    /// Index of a layer that a script created.
    Created(usize),
}

/// The draw order of a scene, from the back to the front. Scripts count with it in
/// `getLayerIndex()` and change it with `sortLayer()`.
pub(super) struct LayerOrder {
    /// Names of the objects of the scene.
    names: Vec<String>,
    order: Vec<OrderedLayer>,
    /// Whether it differs from the order of the scene with the created layers after it.
    is_sorted: bool,
}

impl LayerOrder {
    pub(super) fn new(names: Vec<String>) -> Self {
        Self {
            order: (0..names.len()).map(OrderedLayer::Object).collect(),
            names,
            is_sorted: false,
        }
    }

    fn position(&self, name: &str) -> Option<usize> {
        self.order.iter().position(|layer| match layer {
            OrderedLayer::Object(index) => self.names[*index] == name,
            OrderedLayer::Created(created) => created == name,
        })
    }

    pub(super) fn add(&mut self, name: &str) {
        self.order.push(OrderedLayer::Created(name.to_string()));
    }

    pub(super) fn remove(&mut self, name: &str) {
        if let Some(position) = self.position(name) {
            self.order.remove(position);
        }
    }

    pub(super) fn sort(&mut self, name: &str, index: usize) {
        if let Some(position) = self.position(name) {
            let layer = self.order.remove(position);
            self.order.insert(index.min(self.order.len()), layer);
            self.is_sorted = true;
        }
    }

    /// The nodes and the created layers in the order they are drawn. `node_objects` has the index of
    /// the object of every node.
    pub(super) fn slots<'a>(
        &self,
        node_objects: &[usize],
        created: impl Iterator<Item = &'a str>,
    ) -> Vec<DrawSlot> {
        let nodes = (0..node_objects.len()).map(DrawSlot::Node);
        if !self.is_sorted {
            let created = created.enumerate().map(|(i, _)| DrawSlot::Created(i));
            return nodes.chain(created).collect();
        }
        let created: HashMap<&str, usize> =
            created.enumerate().map(|(i, name)| (name, i)).collect();
        let mut of_object = vec![Vec::new(); self.names.len()];
        for (node, &object) in node_objects.iter().enumerate() {
            of_object[object].push(DrawSlot::Node(node));
        }
        let mut slots = Vec::with_capacity(node_objects.len() + created.len());
        for layer in &self.order {
            match layer {
                OrderedLayer::Object(index) => slots.append(&mut of_object[*index]),
                OrderedLayer::Created(name) => {
                    slots.extend(created.get(name.as_str()).copied().map(DrawSlot::Created));
                }
            }
        }
        // Objects that a script removed are still there for the layers that sample them.
        slots.extend(of_object.into_iter().flatten());
        slots
    }
}

/// Uniforms of one of the layers that draw with the same pass.
pub(super) struct PassInstance {
    /// `None` if the vertex shader samples textures: then all layers share the ones of the pass.
    vs: Option<(wgpu::Buffer, wgpu::BindGroup)>,
    /// `None` if the pass draws the pages of a spritesheet.
    fs: Option<(wgpu::Buffer, wgpu::BindGroup)>,
}

impl PassInstance {
    pub(super) fn new(
        gpu: &GpuContext,
        pass: &CompiledPass,
        fallback_white: &Arc<GpuTexture>,
        name: &str,
    ) -> Self {
        let uniforms = |stage: &str, size: u64| {
            gpu.device().create_buffer(&wgpu::BufferDescriptor {
                label: Some(&format!("dyn-{stage}-ubo-{name}")),
                size,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            })
        };
        let has_own_vs = pass.vs_samplers.is_empty()
            && pass.vs_ubo.is_some()
            && pass.vs_uniforms.buffer_size > 0;
        let vs = has_own_vs.then(|| {
            let ubo = uniforms("vs", u64::from(pass.vs_uniforms.buffer_size.max(16)));
            let bind_group = gpu.device().create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some(&format!("dyn-vs-bg-{name}")),
                layout: &pass.vs_layout,
                entries: &[wgpu::BindGroupEntry {
                    binding: 0,
                    resource: ubo.as_entire_binding(),
                }],
            });
            (ubo, bind_group)
        });
        let shared = pass.fs_ubo.as_ref();
        let shared = shared.filter(|_| pass.page_fs_bind_groups.is_empty());
        let fs = shared.map(|shared| {
            let ubo = uniforms("fs", shared.size());
            let bind_group = create_stage_bind_group_with_layout(
                gpu.device(),
                &pass.fs_layout,
                &pass.fs_samplers,
                Some(&ubo),
                &pass.textures,
                fallback_white,
            );
            (ubo, bind_group)
        });
        Self { vs, fs }
    }

    /// Writes the uniforms and returns the bind groups of the vertex and the fragment shader. The
    /// second one is `None` if the pass has one for every page.
    pub(super) fn update<'a>(
        &'a self,
        gpu: &GpuContext,
        pass: &'a CompiledPass,
        ctx: &UniformEvalContext<'_>,
        buffer: &mut Vec<u8>,
    ) -> (&'a wgpu::BindGroup, Option<&'a wgpu::BindGroup>) {
        if let Some(ubo) = self
            .vs
            .as_ref()
            .map(|(ubo, _)| ubo)
            .or(pass.vs_ubo.as_ref())
        {
            let (uniforms, size) = (&pass.vs_uniforms.uniforms, pass.vs_uniforms.buffer_size);
            pack_uniform_buffer_into(uniforms, size, ctx, buffer);
            if self.vs.is_some() {
                gpu.queue().write_buffer(ubo, 0, buffer);
            } else {
                upload_ubo_if_changed(gpu.queue(), ubo, &pass.last_vs_ubo, buffer);
            }
        }
        if let Some(ubo) = self
            .fs
            .as_ref()
            .map(|(ubo, _)| ubo)
            .or(pass.fs_ubo.as_ref())
        {
            let (uniforms, size) = (&pass.fs_uniforms.uniforms, pass.fs_uniforms.buffer_size);
            pack_uniform_buffer_into(uniforms, size, ctx, buffer);
            if self.fs.is_some() {
                gpu.queue().write_buffer(ubo, 0, buffer);
            } else {
                upload_ubo_if_changed(gpu.queue(), ubo, &pass.last_fs_ubo, buffer);
            }
        }
        let vs = self
            .vs
            .as_ref()
            .map_or(&pass.vs_bind_group, |(_, group)| group);
        (vs, self.fs.as_ref().map(|(_, group)| group))
    }
}

/// Triangles that a script made, with one material.
pub(super) struct ScriptShape {
    /// Key of the material in the templates of the scene.
    pub(super) material: String,
    format: Vec<ScriptVertexPart>,
    capacity: usize,
    vertices: wgpu::Buffer,
    vertex_count: u32,
    indices: Option<(wgpu::Buffer, wgpu::IndexFormat)>,
    index_count: u32,
}

impl ScriptShape {
    fn new(gpu: &GpuContext, shape: ScriptModelShape) -> Self {
        let buffer = |label: &str, size: usize, usage| {
            gpu.device().create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size: size.next_multiple_of(4).max(16) as u64,
                usage: usage | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            })
        };
        let largest = gpu.device().limits().max_buffer_size as usize & !3;
        let capacity = shape.vertices.min(largest / size_of::<SceneVertex>());
        let index_format = if shape.wide_indices {
            wgpu::IndexFormat::Uint32
        } else {
            wgpu::IndexFormat::Uint16
        };
        let index_size = (shape.indices * index_format.byte_size() as usize).min(largest);
        Self {
            material: normalize_asset_key(&shape.material),
            format: shape.format,
            capacity,
            vertices: buffer(
                "script-model-vertices",
                capacity * size_of::<SceneVertex>(),
                wgpu::BufferUsages::VERTEX,
            ),
            vertex_count: 0,
            indices: (index_size > 0).then(|| {
                let usage = wgpu::BufferUsages::INDEX;
                (
                    buffer("script-model-indices", index_size, usage),
                    index_format,
                )
            }),
            index_count: 0,
        }
    }

    /// Takes the vertices and indices that a script set. `scratch` is only there to be used again.
    fn fill(
        &mut self,
        gpu: &GpuContext,
        data: &ScriptModelData<'_>,
        scratch: &mut Vec<SceneVertex>,
    ) {
        read_vertices(&self.format, data.vertices, self.capacity, scratch);
        if self.indices.is_none() {
            // Scripts blank out what they do not need this time: corners that are all in one place.
            let used = scratch.iter().rposition(|vertex| !vertex.is_blank());
            scratch.truncate(used.map_or(0, |last| (last + 1).next_multiple_of(3)));
        }
        self.vertex_count = scratch.len() as u32;
        if !scratch.is_empty() {
            let bytes = SceneVertex::slice_as_bytes(scratch);
            gpu.queue().write_buffer(&self.vertices, 0, bytes);
        }
        let (Some((buffer, format)), Some(given)) = (&self.indices, data.indices) else {
            return;
        };
        // An index past the vertices must not make the driver read what comes after them.
        let count = self.vertex_count;
        let mut indices: Vec<u8> = match format {
            wgpu::IndexFormat::Uint16 => given
                .as_chunks()
                .0
                .iter()
                .map(|index| u16::from_ne_bytes(*index))
                .flat_map(|index| if u32::from(index) < count { index } else { 0 }.to_ne_bytes())
                .collect(),
            wgpu::IndexFormat::Uint32 => given
                .as_chunks()
                .0
                .iter()
                .map(|index| u32::from_ne_bytes(*index))
                .flat_map(|index| if index < count { index } else { 0 }.to_ne_bytes())
                .collect(),
        };
        indices.truncate(buffer.size() as usize);
        self.index_count = indices.len() as u32 / format.byte_size();
        indices.resize(indices.len().next_multiple_of(4), 0);
        gpu.queue().write_buffer(buffer, 0, &indices);
    }
}

/// Reads up to `limit` vertices whose parts are in the order of `format`.
fn read_vertices(
    format: &[ScriptVertexPart],
    bytes: &[u8],
    limit: usize,
    out: &mut Vec<SceneVertex>,
) {
    out.clear();
    let stride = format.iter().map(|part| part.len()).sum::<usize>() * size_of::<f32>();
    if stride == 0 {
        return;
    }
    out.extend(bytes.chunks_exact(stride).take(limit).map(|bytes| {
        let mut numbers = bytes
            .as_chunks()
            .0
            .iter()
            .map(|number| f32::from_ne_bytes(*number));
        let mut vertex = SceneVertex {
            normal: [0.0, 0.0, 1.0],
            ..SceneVertex::default()
        };
        for part in format {
            let target: &mut [f32] = match part {
                ScriptVertexPart::Position => &mut vertex.pos,
                ScriptVertexPart::Normal => &mut vertex.normal,
                ScriptVertexPart::Tangent => &mut vertex.tangent,
                ScriptVertexPart::Uv => &mut vertex.uv,
                ScriptVertexPart::UvVec4 => &mut vertex.uv4,
                ScriptVertexPart::Color => &mut vertex.color,
            };
            for number in target {
                *number = numbers.next().unwrap_or_default();
            }
        }
        vertex
    }));
}

/// What `thisScene.createModelData()` returned to a script.
pub(super) struct ScriptModel {
    pub(super) shapes: Vec<ScriptShape>,
    /// Whether the script destroyed it. It goes with the last layer that shows it.
    pub(super) is_destroyed: bool,
}

impl ScriptModel {
    pub(super) fn new(gpu: &GpuContext, shapes: Vec<ScriptModelShape>) -> Self {
        Self {
            shapes: shapes
                .into_iter()
                .map(|s| ScriptShape::new(gpu, s))
                .collect(),
            is_destroyed: false,
        }
    }

    pub(super) fn fill(
        &mut self,
        gpu: &GpuContext,
        data: &ScriptModelData<'_>,
        scratch: &mut Vec<SceneVertex>,
    ) {
        if let Some(shape) = self.shapes.get_mut(data.shape) {
            shape.fill(gpu, data, scratch);
        }
    }
}

/// A shape in the frame that is being drawn.
pub(super) struct ScriptShapeDraw<'a> {
    pipeline: &'a PassPipeline,
    vs_bind_group: &'a wgpu::BindGroup,
    fs_bind_group: &'a wgpu::BindGroup,
    vertices: wgpu::Buffer,
    vertex_count: u32,
    indices: Option<(wgpu::Buffer, wgpu::IndexFormat, u32)>,
}

impl<'a> ScriptShapeDraw<'a> {
    /// Returns `None` if there is nothing to draw.
    pub(super) fn new(
        shape: &ScriptShape,
        pass: &'a CompiledPass,
        (vs, fs): (&'a wgpu::BindGroup, Option<&'a wgpu::BindGroup>),
    ) -> Option<Self> {
        let indices = shape.indices.as_ref();
        let count = if indices.is_some() {
            shape.index_count
        } else {
            shape.vertex_count
        };
        (count >= 3 && shape.vertex_count > 0).then(|| Self {
            pipeline: &pass.pipeline,
            vs_bind_group: vs,
            fs_bind_group: fs.unwrap_or(&pass.fs_bind_group),
            vertices: shape.vertices.clone(),
            vertex_count: shape.vertex_count,
            indices: indices.map(|(buffer, format)| (buffer.clone(), *format, shape.index_count)),
        })
    }

    pub(super) fn record(&self, pass: &mut wgpu::RenderPass<'_>) {
        pass.set_pipeline(self.pipeline);
        pass.set_bind_group(0, self.vs_bind_group, &[]);
        pass.set_bind_group(1, self.fs_bind_group, &[]);
        pass.set_vertex_buffer(0, self.vertices.slice(..));
        if let Some((buffer, format, count)) = &self.indices {
            pass.set_index_buffer(buffer.slice(..), *format);
            pass.draw_indexed(0..*count, 0, 0..1);
        } else {
            pass.draw(0..self.vertex_count, 0..1);
        }
    }
}

/// Where a layer that a script created is, and how it looks.
#[derive(Debug, Clone, Copy)]
pub(super) struct Placement {
    pub(super) visible: bool,
    pub(super) origin: [f32; 3],
    pub(super) scale: [f32; 3],
    /// In radians.
    pub(super) angles: [f32; 3],
    pub(super) color: [f32; 3],
    pub(super) alpha: f32,
}

impl Placement {
    pub(super) const fn new() -> Self {
        Self {
            visible: true,
            origin: [0.0; 3],
            scale: [1.0; 3],
            angles: [0.0; 3],
            color: [1.0; 3],
            alpha: 1.0,
        }
    }

    pub(super) fn matrix(&self) -> Mat4 {
        let ([x, y, z], [ax, ay, az], [sx, sy, sz]) = (self.origin, self.angles, self.scale);
        Mat4::mul(
            Mat4::translate(x, y, z),
            Mat4::mul(Mat4::rotate_euler_xyz(ax, ay, az), Mat4::scale(sx, sy, sz)),
        )
    }

    pub(super) fn change(&mut self, changes: &ScriptLayerChanges) {
        self.visible = changes.visible.unwrap_or(self.visible);
        self.origin = changes.origin.unwrap_or(self.origin);
        self.scale = changes.scale.unwrap_or(self.scale);
        let angles = changes.angles.map(|angles| angles.map(f32::to_radians));
        self.angles = angles.unwrap_or(self.angles);
        self.color = changes.color.unwrap_or(self.color);
        self.alpha = changes.alpha.unwrap_or(self.alpha);
    }
}

/// The file with what the scripts of a wallpaper keep between runs.
pub(super) struct ScriptStorage {
    path: PathBuf,
    written: Cell<Option<Instant>>,
}

impl ScriptStorage {
    pub(super) fn new(path: &Path) -> Self {
        Self {
            path: path.to_path_buf(),
            written: Cell::new(None),
        }
    }

    pub(super) fn read(&self) -> Option<String> {
        std::fs::read_to_string(&self.path).ok()
    }

    /// Whether enough time has passed since the last write.
    pub(super) fn is_due(&self) -> bool {
        let written = self.written.get();
        written.is_none_or(|written| written.elapsed() >= STORAGE_INTERVAL)
    }

    pub(super) fn write(&self, json: &str) {
        self.written.set(Some(Instant::now()));
        // Another file first: a computer that turns off must not leave half of it.
        let written = self
            .path
            .with_extension(format!("{}.tmp", std::process::id()));
        let result = self
            .path
            .parent()
            .map_or(Ok(()), std::fs::create_dir_all)
            .and_then(|()| std::fs::write(&written, json))
            .and_then(|()| std::fs::rename(&written, &self.path));
        if let Err(err) = result {
            let _ = std::fs::remove_file(&written);
            tracing::warn!(file = %self.path.display(), %err, "cannot keep what the scripts stored");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sorted_layer_takes_its_place_and_moves_the_others() {
        let names = ["Sky", "Hero", "Clock"].map(str::to_string).to_vec();
        let mut order = LayerOrder::new(names);
        // `Hero` draws two nodes and `Clock` none.
        let nodes = [0, 1, 1];
        let slots = |order: &LayerOrder, created: &[&str]| -> String {
            let slots = order.slots(&nodes, created.iter().copied());
            let names = slots.into_iter().map(|slot| match slot {
                DrawSlot::Node(index) => index.to_string(),
                DrawSlot::Created(index) => created[index].to_string(),
            });
            names.collect::<Vec<_>>().join(" ")
        };
        order.add("a");
        order.add("b");
        assert_eq!(slots(&order, &["a", "b"]), "0 1 2 a b");
        order.sort("a", 1);
        assert_eq!(slots(&order, &["a", "b"]), "0 a 1 2 b");
        // The later one goes below the one that was there.
        order.sort("b", 1);
        assert_eq!(slots(&order, &["a", "b"]), "0 b a 1 2");
        order.sort("Sky", 99);
        order.sort("nobody", 0);
        order.remove("b");
        assert_eq!(slots(&order, &["a"]), "a 1 2 0");
    }

    #[test]
    fn vertices_are_read_in_the_format_of_the_script() {
        let format = [
            ScriptVertexPart::Position,
            ScriptVertexPart::Uv,
            ScriptVertexPart::Color,
        ];
        let bytes: Vec<u8> = (1..=20).flat_map(|n| (n as f32).to_ne_bytes()).collect();
        let mut vertices = Vec::new();
        read_vertices(&format, &bytes, 10, &mut vertices);
        // Twenty numbers are two vertices, and a rest.
        assert_eq!(vertices.len(), 2);
        assert_eq!(vertices[1].pos, [10.0, 11.0, 12.0]);
        assert_eq!(vertices[1].uv, [13.0, 14.0]);
        assert_eq!(vertices[1].color, [15.0, 16.0, 17.0, 18.0]);
        assert_eq!(vertices[1].normal, [0.0, 0.0, 1.0]);
        read_vertices(&format, &bytes, 1, &mut vertices);
        assert_eq!(vertices.len(), 1);
        read_vertices(&[], &bytes, 10, &mut vertices);
        assert!(vertices.is_empty());
    }

    #[test]
    fn stored_values_survive_in_a_folder_that_did_not_exist() {
        let folder = std::env::temp_dir().join(format!("frame_storage_{}", std::process::id()));
        let storage = ScriptStorage::new(&folder.join("deep").join("1.json"));
        assert_eq!(storage.read(), None);
        assert!(storage.is_due());
        storage.write("{\"a\":1}");
        assert!(!storage.is_due());
        storage.write("{\"a\":2}");
        assert_eq!(storage.read().as_deref(), Some("{\"a\":2}"));
        assert_eq!(std::fs::read_dir(folder.join("deep")).unwrap().count(), 1);
        let _ = std::fs::remove_dir_all(folder);
    }
}
