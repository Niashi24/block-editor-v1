use core::f32;
use std::{
    fs::{self, File},
    io::BufWriter,
    path::Path,
};

use bevy::{
    app::{Plugin, PostUpdate}, asset::{
        Asset, AssetApp, AssetEvent, AssetEventSystems, AssetId, AssetLoader, Assets,
        AsyncWriteExt, Handle, RenderAssetUsages, saver::AssetSaver,
    }, ecs::{
        change_detection::DetectChangesMut,
        component::Component,
        error::{BevyError, ContextExt},
        message::MessageReader,
        query::Changed,
        schedule::IntoScheduleConfigs,
        system::{Query, Res, ResMut},
        template::FromTemplate,
    }, image::Image, log::info, material::AlphaMode, math::{Dir3, IVec3, Isometry3d, Quat, UVec2, Vec2, Vec3, Vec3A}, mesh::{Indices, Mesh, Mesh3d, PrimitiveTopology}, pbr::{MeshMaterial3d, StandardMaterial}, platform::{
        collections::{HashMap, HashSet},
        hash::FixedHasher,
    }, reflect::{Reflect, TypePath}, render::RenderSystems, shape::{Plane3d, Ray3d}, transform::components::Transform,
};

use parry3d::{
    math::{Pose3, Vec3 as Vec3P, Vector},
    partitioning::Bvh,
    query::Ray,
    shape::{Cuboid, FeatureId, Shape},
};
use relative_path::RelativePathBuf;
use ron::ser::PrettyConfig;
use serde::{Deserialize, Serialize};
use tiny_bail::{or_continue, or_return};

use crate::{TileFace, scene::PathExt};

pub struct TilemapPlugin;

impl Plugin for TilemapPlugin {
    fn build(&self, app: &mut bevy::app::App) {
        app.init_asset::<TilemapAsset>()
            // .init_asset_loader::<TilemapLoader>()
            .init_asset::<TilesetAsset>()
            .init_asset_loader::<TilesetLoader>();

        let mut tileset_assets = app.world_mut().resource_mut::<Assets<TilemapAsset>>();

        tileset_assets
            .insert(&Handle::default(), TilemapAsset::default())
            .unwrap();

        let mut tileset_assets = app.world_mut().resource_mut::<Assets<TilesetAsset>>();

        tileset_assets
            .insert(&Handle::default(), TilesetAsset::default())
            .unwrap();

        app.add_systems(
            PostUpdate,
            (
                Tilemap::mark_tilemaps_as_changed_if_their_assets_changed,
                Tilemap::regenerate_modified_tilemaps,
            )
                .chain()
                .after(AssetEventSystems)
                .before(RenderSystems::ExtractCommands),
        );
    }
}

pub fn tilemap_coord_to_center(coord: IVec3) -> Vec3 {
    coord.as_vec3() + Vec3::splat(0.5)
}

pub fn tilemap_coord_to_pose(coord: IVec3) -> Pose3 {
    Pose3::from_translation(Vec3P::from_array(tilemap_coord_to_center(coord).to_array()))
}

#[derive(Default, Component)]
pub struct TilemapCollision {
    bvh: Bvh,
    tile_to_node: HashMap<IVec3, u32>,
    node_to_shape: HashMap<u32, (Box<dyn Shape>, IVec3)>,
    node_idx: u32,
}

impl Clone for TilemapCollision {
    fn clone(&self) -> Self {
        Self {
            bvh: self.bvh.clone(),
            tile_to_node: self.tile_to_node.clone(),
            node_to_shape: self.node_to_shape.iter()
                .map(|(&i, (s, p))| (i, (s.clone_dyn(), *p)))
                .collect(),
            node_idx: self.node_idx.clone(),
        }
    }
}

impl<'a> From<&'a HashMap<IVec3, TileData>> for TilemapCollision {
    fn from(value: &'a HashMap<IVec3, TileData>) -> Self {
        let mut out = TilemapCollision::default();

        for (&pos, tile) in value.iter() {
            out.add(pos, tile);
        }

        out
    }
}

impl TilemapCollision {
    pub fn add(&mut self, pos: IVec3, tile: &TileData) {
        self.remove_at(pos);

        match tile.tile_type {
            TileType::Cube(_) => {
                let transform = tilemap_coord_to_pose(pos);

                let cube = Cuboid::new(Vector::splat(0.5));
                let aabb = cube.aabb(&transform);

                self.bvh.insert(aabb, self.node_idx);
                self.tile_to_node.insert(pos, self.node_idx);
                self.node_to_shape
                    .insert(self.node_idx, (Box::new(cube), pos));
                self.node_idx += 1;
            }
        }
    }

    pub fn remove_at(&mut self, pos: IVec3) {
        let Some(node) = self.tile_to_node.get(&pos) else {
            return;
        };

        self.bvh.remove(*node);
        self.node_to_shape.remove(node);
        self.tile_to_node.remove(&pos);
    }

    pub fn ray_intersection(&self, ray: Ray3d) -> Option<TilemapRayHit> {
        let ray_parry = Ray {
            origin: Vec3P::from_array(ray.origin.to_array()),
            dir: Vec3P::from_array(ray.direction.to_array()),
        };

        let (node, _hit_time) =
            self.bvh
                .cast_ray(&ray_parry, f32::INFINITY, |node, best_hit| {
                    let (shape, pos) = &self.node_to_shape[&node];
                    let pose = tilemap_coord_to_pose(*pos);
                    shape.cast_ray(&pose, &ray_parry, best_hit, true)
                })?;

        let (shape, pos) = &self.node_to_shape[&node];
        let pose = tilemap_coord_to_pose(*pos);
        let hit = shape
            .cast_ray_and_get_normal(&pose, &ray_parry, f32::INFINITY, true)
            .unwrap();

        let face = if shape.is::<Cuboid>() {
            TileFace::Cube(match hit.feature {
                FeatureId::Face(i) => match i {
                    3 => Dir::X,
                    0 => Dir::NegX,
                    4 => Dir::Y,
                    1 => Dir::NegY,
                    5 => Dir::Z,
                    2 => Dir::NegZ,
                    _ => {
                        panic!("Unknown face id: {i}");
                    }
                },
                unknown => {
                    panic!("Unknown feature for Cuboid: {unknown:?}");
                }
            })
        } else {
            panic!("Unknown shape: {:?}", shape.as_typed_shape());
        };

        // hit.feature

        Some(TilemapRayHit {
            time_of_impact: hit.time_of_impact,
            hit_normal: Vec3::from_array(hit.normal.to_array()),
            tile: *pos,
            face,
        })
    }
}

#[derive(Component, Clone, FromTemplate)]
#[require(Transform, Mesh3d, MeshMaterial3d<StandardMaterial>)]
pub struct Tilemap(pub Handle<TilemapAsset>);

impl Tilemap {
    pub fn regenerate_modified_tilemaps(
        mut tilemap_query: Query<
            (
                &Tilemap,
                &mut Mesh3d,
                &mut MeshMaterial3d<StandardMaterial>,
                Option<&mut TilemapCollision>,
            ),
            Changed<Tilemap>,
        >,
        tilemaps: Res<Assets<TilemapAsset>>,
        tilesets: Res<Assets<TilesetAsset>>,
        images: Res<Assets<Image>>,
        mut meshes: ResMut<Assets<Mesh>>,
        mut materials: ResMut<Assets<StandardMaterial>>,
    ) {
        for (tilemap, mut mesh_3d, mut mesh_material, collision) in tilemap_query.iter_mut() {

            let tilemap = or_continue!(tilemaps.get(&tilemap.0));
            let tileset = or_continue!(tilesets.get(&tilemap.tileset));
            let tileset_image = or_continue!(images.get(&tileset.image));
            // dbg!(tilemap, tileset, tileset_image);

            let mesh = tilemap.create_mesh(tileset, tileset_image);

            if let Some(mut mesh_asset) = meshes.get_mut(&mesh_3d.0) {
                *mesh_asset = mesh;
            } else {
                info!("Added new mesh instead of modifying old: will flicker.");
                mesh_3d.0 = meshes.add(mesh);
            }

            let mut material = StandardMaterial::from(tileset.image.clone());
            material.alpha_mode = AlphaMode::Mask(0.5);

            if let Some(mut material_asset) = materials.get_mut(&mesh_material.0) {
                *material_asset = material;
            } else {
                mesh_material.0 = materials.add(material);
            }

            // let material = materials.add(StandardMaterial::from(tileset.image.clone()));
            // mesh_material.0 = material;

            if let Some(mut collision) = collision {
                *collision = TilemapCollision::from(&tilemap.tiles);
            }
        }
    }

    fn mark_tilemaps_as_changed_if_their_assets_changed(
        mut tilemaps: Query<&mut Tilemap>,
        mut tilemap_asset_events: MessageReader<AssetEvent<TilemapAsset>>,
        mut tileset_asset_events: MessageReader<AssetEvent<TilesetAsset>>,
        mut image_asset_events: MessageReader<AssetEvent<Image>>,
        tilemap_assets: Res<Assets<TilemapAsset>>,
        tileset_assets: Res<Assets<TilesetAsset>>,
        images: Res<Assets<Image>>,
        // assets:
    ) {
        let mut changed_tilemaps: HashSet<AssetId<TilemapAsset>, FixedHasher> = HashSet::new();
        for event in tilemap_asset_events.read() {
            match event {
                AssetEvent::Modified { id } | AssetEvent::LoadedWithDependencies { id } => {
                    changed_tilemaps.insert(*id);
                }
                _ => {}
            }
        }
        let mut changed_tilesets = HashSet::new();
        for event in tileset_asset_events.read() {
            match event {
                AssetEvent::Modified { id } | AssetEvent::LoadedWithDependencies { id } => {
                    changed_tilesets.insert(*id);
                }
                _ => {}
            }
        }
        let mut changed_images = HashSet::new();
        for event in image_asset_events.read() {
            match event {
                AssetEvent::Modified { id } | AssetEvent::LoadedWithDependencies { id } => {
                    changed_images.insert(*id);
                }
                _ => {}
            }
        }

        if changed_tilemaps.is_empty() {
            return;
        }

        for mut tilemap in tilemaps.iter_mut() {
            if changed_tilemaps.contains(&tilemap.0.id()) {
                tilemap.set_changed();
                continue;
            }
            if let Some(tilemap_asset) = tilemap_assets.get(&tilemap.0) {
                if changed_tilesets.contains(&tilemap_asset.tileset.id()) {
                    tilemap.set_changed();
                    continue;
                }

                if let Some(tileset_asset) = tileset_assets.get(&tilemap_asset.tileset) {
                    if changed_images.contains(&tileset_asset.image.id()) {
                        tilemap.set_changed();
                        continue;
                    }
                }
            }
        }
    }
}

pub struct TilemapRayHit {
    pub time_of_impact: f32,
    pub hit_normal: Vec3,
    pub tile: IVec3,
    pub face: TileFace,
}

#[derive(Clone, Debug, Default, Asset, Reflect)]
pub struct TilemapAsset {
    pub tiles: HashMap<IVec3, TileData>,
    pub tileset: Handle<TilesetAsset>,
}

#[derive(Clone, Debug, Default, Asset, Reflect)]
pub struct TilesetAsset {
    pub image: Handle<Image>,
    pub tile_size: UVec2,
}

impl TilesetAsset {
    pub fn uv(&self, image: &Image, i: u32) -> [[f32; 2]; 2] {
        if self.tile_size.x == 0 || self.tile_size.y == 0 {
            return [[0.0; 2]; 2];
        }

        let tiles_wide = image.width() / self.tile_size.x;
        let (tl_x, tl_y) = (i % tiles_wide, i / tiles_wide);
        let (tl_x, tl_y) = (tl_x * self.tile_size.x, tl_y * self.tile_size.y);
        let (br_x, br_y) = (tl_x + self.tile_size.x, tl_y + self.tile_size.y);

        [
            [tl_x as f32 + 0.1, tl_y as f32 + 0.1],
            [br_x as f32 - 0.1, br_y as f32 - 0.1],
        ]
        .map(|f| [f[0] / image.width() as f32, f[1] / image.height() as f32])
    }

    /// Goes from uv (0-1) to tile index
    pub fn iuv(&self, image: &Image, [u, v]: [f32; 2]) -> u32 {
        if self.tile_size.x == 0 || self.tile_size.y == 0 {
            return 0;
        }
        let tiles_wide = image.width() / self.tile_size.x;
        let x = (tiles_wide as f32 * u) as u32;
        let tiles_high = image.height() / self.tile_size.y;
        let y = (tiles_high as f32 * v) as u32;

        y * tiles_wide + x
    }

    pub fn save(&self, path: &Path) -> Result<(), BevyError> {

        let image_path = self.image.path().context("tileset must have image")?.path();

        let image = image_path.relative_to(path.parent().unwrap())?;

        let serializable = SerializableTilesetAsset { image, tile_size: self.tile_size };

        let s = ron::ser::to_string_pretty(&serializable, PrettyConfig::default())?;

        std::fs::write(path, s.as_bytes())?;

        Ok(())
    }
}

#[derive(Default, TypePath)]
struct TilesetLoader;

impl AssetLoader for TilesetLoader {
    type Asset = TilesetAsset;

    type Settings = ();

    type Error = BevyError;

    async fn load(
        &self,
        reader: &mut dyn bevy::asset::io::Reader,
        _: &Self::Settings,
        load_context: &mut bevy::asset::LoadContext<'_>,
    ) -> Result<Self::Asset, Self::Error> {
        let mut bytes = Vec::new();
        reader.read_to_end(&mut bytes).await?;

        let deserialized: SerializableTilesetAsset = ron::de::from_bytes(&bytes)?;

        let image_path = deserialized.image.to_logical_path(ContextExt::with_context(
            load_context.path().path().parent(),
            || "parent directory of tileset",
        )?);

        let image = load_context.load::<Image>(image_path);

        Ok(TilesetAsset {
            image,
            tile_size: deserialized.tile_size,
        })
    }

    fn extensions(&self) -> &[&str] {
        &["tsr"]
    }
}

#[derive(TypePath)]
struct TilesetSaver;

impl AssetSaver for TilesetSaver {
    type Asset = TilesetAsset;

    type Settings = ();

    type OutputLoader = TilesetLoader;

    type Error = BevyError;

    async fn save(
        &self,
        writer: &mut bevy::asset::io::Writer,
        asset: bevy::asset::saver::SavedAsset<'_, '_, Self::Asset>,
        _: &Self::Settings,
        asset_path: bevy::asset::AssetPath<'_>,
    ) -> Result<<Self::OutputLoader as AssetLoader>::Settings, Self::Error> {
        let image_path = ContextExt::context(asset.image.path(), "saving tileset image path")?;

        let rel_path = image_path
            .path()
            .relative_to(asset_path.path().parent().unwrap())?;

        let serializable = SerializableTilesetAsset {
            image: rel_path,
            tile_size: asset.tile_size,
        };

        let s = ron::ser::to_string_pretty(&serializable, PrettyConfig::default())?;

        Ok(writer.write_all(&s.as_bytes()).await?)
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct SerializableTilemapData {
    pub tiles: HashMap<IVec3, TileData>,
    pub tileset: Option<RelativePathBuf>,
}
impl SerializableTilemapData {
    pub(crate) fn save(&self, path: &Path) -> Result<(), BevyError> {
        let file = File::create(path).context("create file")?;
        let mut file = BufWriter::new(file);
        ron::Options::default().to_io_writer_pretty(&mut file, &self, PrettyConfig::new())?;

        println!("Successfully saved tilemap.");

        Ok(())
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct SerializableTilesetAsset {
    pub image: RelativePathBuf,
    pub tile_size: UVec2,
}

impl TilemapAsset {
    pub fn insert(&mut self, pos: IVec3, tile: TileData) -> Option<TileData> {
        self.tiles.insert(pos, tile)
    }

    pub fn get(&self, pos: IVec3) -> Option<&TileData> {
        self.tiles.get(&pos)
    }

    pub fn get_tile(&self, pos: IVec3, face: TileFace) -> Option<u32> {
        let tile = self.get(pos)?;
        tile.get_tile(face)
    }

    pub fn remove_at(&mut self, pos: IVec3) -> Option<TileData> {
        self.tiles.remove(&pos)
    }

    // pub fn export(&self, tilemap_image: Option<&TilemapImage>, path: &Path, scene_dir: &Path) {
    //     let mut root = gltf::Root::default();

    //     let image_path: Option<String> = self
    //         .tileset
    //         .as_ref()
    //         // .map(|img| img.path.to_logical_path(scene_path))
    //         .map(|img| {
    //             // dbg!(&img.path, );
    //             let img_path = img.to_logical_path(scene_dir);
    //             // dbg!(&img_path);
    //             let export_to_img = img_path.relative_to(path);
    //             export_to_img.unwrap().to_string()
    //         });
    //     // let image_path = format!("../assets/{}", image_path);

    //     let image = root.push(gltf::Image {
    //         buffer_view: None,
    //         mime_type: None,
    //         name: None,
    //         uri: image_path,
    //         extensions: Default::default(),
    //         extras: Default::default(),
    //     });

    //     let sampler = root.push(gltf::texture::Sampler {
    //         mag_filter: Some(Checked::Valid(gltf_json::texture::MagFilter::Nearest)),
    //         min_filter: None,
    //         name: None,
    //         wrap_s: Checked::Valid(gltf_json::texture::WrappingMode::Repeat),
    //         wrap_t: Checked::Valid(gltf_json::texture::WrappingMode::Repeat),
    //         extensions: Default::default(),
    //         extras: Default::default(),
    //     });

    //     let texture = root.push(gltf::Texture {
    //         name: None,
    //         sampler: Some(sampler),
    //         source: image,
    //         extensions: Default::default(),
    //         extras: Default::default(),
    //     });

    //     let material = root.push(gltf::Material {
    //         alpha_cutoff: Some(AlphaCutoff(0.5)),
    //         alpha_mode: Checked::Valid(gltf::material::AlphaMode::Mask),
    //         double_sided: false,
    //         name: None,
    //         pbr_metallic_roughness: PbrMetallicRoughness {
    //             base_color_texture: Some(Info {
    //                 index: texture,
    //                 tex_coord: 0,
    //                 extensions: Default::default(),
    //                 extras: Default::default(),
    //             }),
    //             ..Default::default()
    //         },
    //         normal_texture: None,
    //         occlusion_texture: None,
    //         emissive_texture: None,
    //         emissive_factor: EmissiveFactor::default(),
    //         extensions: Default::default(),
    //         extras: Default::default(),
    //     });

    //     let meshes = [self.create_mesh(tilemap_image)];

    //     let mut buf = Vec::new();
    //     struct MeshBuffer {
    //         min_position: [f32; 3],
    //         max_position: [f32; 3],
    //         offset: usize,

    //         num_vertices: usize,
    //         indices_offset: usize,
    //         index_count: usize,
    //         indices_component_type: gltf::accessor::ComponentType,
    //     }
    //     let mut mesh_buffers = Vec::with_capacity(meshes.len());
    //     for mesh in meshes {
    //         let position = mesh.attribute(Mesh::ATTRIBUTE_POSITION.id).unwrap();
    //         let mut min = [f32::MAX; 3];
    //         let mut max = [f32::MIN; 3];
    //         for &[x, y, z] in position.as_float3().unwrap() {
    //             min[0] = min[0].min(x);
    //             max[0] = max[0].max(x);
    //             min[1] = min[1].min(y);
    //             max[1] = max[1].max(y);
    //             min[2] = min[2].min(z);
    //             max[2] = max[2].max(z);
    //         }

    //         let start_index = buf.len();
    //         let packed = mesh.create_packed_vertex_buffer_data();
    //         // mesh.write_packed_vertex_buffer_data(WriteOnly::from_mut(&mut buf));
    //         buf.extend_from_slice(&packed);
    //         pad_to_4(&mut buf);

    //         let indices_offset = buf.len();
    //         let (index_count, indices_component_type) = match mesh.indices().unwrap() {
    //             bevy::mesh::Indices::U16(indices) => {
    //                 for i in indices {
    //                     buf.extend_from_slice(&i.to_le_bytes());
    //                 }
    //                 (indices.len(), gltf::accessor::ComponentType::U16)
    //             }
    //             bevy::mesh::Indices::U32(indices) => {
    //                 for i in indices {
    //                     buf.extend_from_slice(&i.to_le_bytes());
    //                 }
    //                 (indices.len(), gltf::accessor::ComponentType::U32)
    //             }
    //         };

    //         pad_to_4(&mut buf);

    //         mesh_buffers.push(MeshBuffer {
    //             min_position: min,
    //             max_position: max,
    //             offset: start_index,
    //             num_vertices: mesh.count_vertices(),
    //             indices_offset,
    //             index_count,
    //             indices_component_type,
    //         })
    //     }

    //     let buffer = root.push(gltf::Buffer {
    //         byte_length: USize64::from(buf.len()),
    //         extensions: Default::default(),
    //         extras: Default::default(),
    //         name: None,
    //         uri: Some("buffer0.bin".into()),
    //     });

    //     const VERTEX_SIZE: usize = 32; // 12 + 12 + 8

    //     let mut primitives = Vec::new();

    //     for view in mesh_buffers {
    //         let buffer_view = root.push(gltf::buffer::View {
    //             buffer,
    //             byte_length: USize64::from(view.num_vertices * VERTEX_SIZE),
    //             byte_offset: Some(USize64::from(view.offset)),
    //             byte_stride: Some(gltf::buffer::Stride(VERTEX_SIZE)),
    //             name: None,
    //             target: Some(Checked::Valid(gltf::buffer::Target::ArrayBuffer)),
    //             extensions: Default::default(),
    //             extras: Default::default(),
    //         });

    //         let position = root.push(gltf::Accessor {
    //             buffer_view: Some(buffer_view),
    //             byte_offset: Some(USize64(0)),
    //             count: USize64::from(view.num_vertices),
    //             component_type: Checked::Valid(gltf::accessor::GenericComponentType(
    //                 gltf::accessor::ComponentType::F32,
    //             )),
    //             extensions: Default::default(),
    //             extras: Default::default(),
    //             type_: Checked::Valid(gltf::accessor::Type::Vec3),
    //             min: Some(gltf::Value::from(Vec::from(view.min_position))),
    //             max: Some(gltf::Value::from(Vec::from(view.max_position))),
    //             name: None,
    //             normalized: false,
    //             sparse: None,
    //         });

    //         let normal = root.push(gltf::Accessor {
    //             buffer_view: Some(buffer_view),
    //             byte_offset: Some(USize64::from(3 * size_of::<f32>())),
    //             count: USize64::from(view.num_vertices),
    //             component_type: Checked::Valid(gltf::accessor::GenericComponentType(
    //                 gltf::accessor::ComponentType::F32,
    //             )),
    //             extensions: Default::default(),
    //             extras: Default::default(),
    //             type_: Checked::Valid(gltf::accessor::Type::Vec3),
    //             min: None,
    //             max: None,
    //             name: None,
    //             normalized: false,
    //             sparse: None,
    //         });

    //         let uv = root.push(gltf::Accessor {
    //             buffer_view: Some(buffer_view),
    //             byte_offset: Some(USize64::from(6 * size_of::<f32>())),
    //             count: USize64::from(view.num_vertices),
    //             component_type: Checked::Valid(gltf::accessor::GenericComponentType(
    //                 gltf::accessor::ComponentType::F32,
    //             )),
    //             extensions: Default::default(),
    //             extras: Default::default(),
    //             type_: Checked::Valid(gltf::accessor::Type::Vec2),
    //             min: None,
    //             max: None,
    //             name: None,
    //             normalized: false,
    //             sparse: None,
    //         });

    //         let indices_buffer_view = root.push(gltf::buffer::View {
    //             buffer,
    //             byte_length: USize64::from(
    //                 view.index_count
    //                     * match view.indices_component_type {
    //                         gltf::accessor::ComponentType::U16 => 2,
    //                         gltf::accessor::ComponentType::U32 => 4,
    //                         _ => unreachable!(),
    //                     },
    //             ),
    //             byte_offset: Some(USize64::from(view.indices_offset)),
    //             byte_stride: None,
    //             name: None,
    //             target: Some(Checked::Valid(gltf::buffer::Target::ElementArrayBuffer)),
    //             extensions: Default::default(),
    //             extras: Default::default(),
    //         });
    //         let indices = root.push(gltf::Accessor {
    //             buffer_view: Some(indices_buffer_view),
    //             byte_offset: Some(USize64(0)),
    //             count: USize64::from(view.index_count),
    //             component_type: Checked::Valid(gltf_json::accessor::GenericComponentType(
    //                 view.indices_component_type,
    //             )),
    //             extensions: Default::default(),
    //             extras: Default::default(),
    //             type_: Checked::Valid(gltf::accessor::Type::Scalar),
    //             min: None,
    //             max: None,
    //             name: None,
    //             normalized: false,
    //             sparse: None,
    //         });

    //         let primitive = gltf::mesh::Primitive {
    //             attributes: {
    //                 let mut map = BTreeMap::new();
    //                 map.insert(Checked::Valid(gltf::mesh::Semantic::Positions), position);
    //                 map.insert(Checked::Valid(gltf::mesh::Semantic::Normals), normal);
    //                 map.insert(Checked::Valid(gltf::mesh::Semantic::TexCoords(0)), uv);
    //                 map
    //             },
    //             extensions: Default::default(),
    //             extras: Default::default(),
    //             indices: Some(indices),
    //             material: Some(material),
    //             mode: Checked::Valid(gltf::mesh::Mode::Triangles),
    //             targets: None,
    //         };

    //         primitives.push(primitive);
    //     }

    //     let mesh = root.push(gltf::Mesh {
    //         extensions: Default::default(),
    //         extras: Default::default(),
    //         name: None,
    //         primitives,
    //         weights: None,
    //     });

    //     let node = root.push(gltf::Node {
    //         mesh: Some(mesh),
    //         ..Default::default()
    //     });

    //     root.push(gltf::Scene {
    //         extensions: Default::default(),
    //         extras: Default::default(),
    //         name: None,
    //         nodes: vec![node],
    //     });

    //     let _ = fs::create_dir("tilemap");
    //     let writer = fs::File::create("tilemap/tilemap.gltf").unwrap();
    //     gltf::serialize::to_writer_pretty(writer, &root).unwrap();

    //     let mut writer = fs::File::create("tilemap/buffer0.bin").unwrap();
    //     writer.write_all(&buf).unwrap();

    //     println!("Successfully exported.");
    // }

    pub fn create_mesh(&self, tileset: &TilesetAsset, image: &Image) -> Mesh {
        let mut mesh = Mesh::new(
            PrimitiveTopology::TriangleList,
            RenderAssetUsages::default(),
        )
        .with_inserted_indices(Indices::U32(vec![]))
        .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, Vec::<Vec3>::new())
        .with_inserted_attribute(Mesh::ATTRIBUTE_NORMAL, Vec::<[f32; 3]>::new())
        .with_inserted_attribute(Mesh::ATTRIBUTE_UV_0, Vec::<[f32; 2]>::new());

        for (pos, tile) in self.tiles.iter() {
            match tile.tile_type {
                TileType::Cube(face_data) => {
                    for (i, dir) in Dir::DIRS.into_iter().enumerate() {
                        let new_pos = *pos + dir.as_ivec3();
                        if self
                            .tiles
                            .get(&new_pos)
                            .is_none_or(|tile| !tile.covers_dir(&dir.inv()))
                        {
                            let translation = tilemap_coord_to_center(*pos) + 0.5 * dir.as_dir3();
                            let _plane = Plane3d {
                                normal: dir.as_dir3(),
                                half_size: Vec2::splat(0.5),
                            };

                            let isometry = Isometry3d {
                                translation: translation.to_vec3a(),
                                rotation: dir.as_rotation(),
                            };

                            let uv = tileset.uv(image, face_data[i]);

                            let plane_mesh = construct_plane_mesh(isometry, uv);

                            // let mut plane_mesh = plane.mesh().build();
                            // plane_mesh = plane_mesh.translated_by(translation);
                            mesh.merge(&plane_mesh).unwrap();
                            // meshes.push(plane_mesh);
                        }
                    }
                }
            }
        }

        mesh
    }

    /// Sets the tile index for the given face at the given tile position.
    /// Returns `None` if there is not a tile at the given position or a face at the given face.
    pub fn set_tile(&mut self, pos: IVec3, face: u8, tile_idx: u32) -> Option<u32> {
        match &mut self.tiles.get_mut(&pos)?.tile_type {
            TileType::Cube(f) => {
                let t = f.get_mut(face as usize)?;
                Some(core::mem::replace(t, tile_idx))
            }
        }
    }
}

fn construct_plane_mesh(isometry: Isometry3d, uv: [[f32; 2]; 2]) -> Mesh {
    let mut positions: Vec<Vec3> = Vec::with_capacity(4);
    let mut normals: Vec<[f32; 3]> = Vec::with_capacity(4);
    // let mut uvs: Vec<[f32; 2]> = Vec::with_capacity(4);

    // let rotation = Quat::default();
    // let rotation = Transform::default().looking_to(normal, Dir3::NEG_Y).rotation;
    let normal = isometry.forward();

    for z in 0..2 {
        for x in 0..2 {
            let tx = x as f32;
            let tz = z as f32;
            let pos = isometry.transform_point(Vec3A::new(0.5 - tx, 0.5 - tz, 0.0)).to_vec3();
            // let pos = rotation * Vec3::new(-0.5 + tx, 0.0, -0.5 + tz) + translation;
            positions.push(pos);
            normals.push(normal.to_array());
        }
    }

    let [min_uv, max_uv] = uv;
    let uvs = vec![
        min_uv,
        [max_uv[0], min_uv[1]],
        [min_uv[0], max_uv[1]],
        max_uv,
    ];
    let indices = vec![3, 1, 2, 0, 2, 1];

    Mesh::new(
        PrimitiveTopology::TriangleList,
        RenderAssetUsages::default(),
    )
    .with_inserted_indices(Indices::U32(indices))
    .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, positions)
    .with_inserted_attribute(Mesh::ATTRIBUTE_NORMAL, normals)
    .with_inserted_attribute(Mesh::ATTRIBUTE_UV_0, uvs)
}

fn pad_to_4(buffer: &mut Vec<u8>) {
    while buffer.len() % 4 != 0 {
        buffer.push(0);
    }
}

#[derive(Debug, Eq, PartialEq, Copy, Clone)]
pub enum Dir {
    Z,
    NegZ,
    X,
    NegX,
    Y,
    NegY,
}

impl Dir {
    pub const DIRS: [Dir; 6] = [Dir::Z, Dir::NegZ, Dir::X, Dir::NegX, Dir::Y, Dir::NegY];

    fn inv(self) -> Self {
        match self {
            Dir::Z => Dir::NegZ,
            Dir::NegZ => Dir::Z,
            Dir::X => Dir::NegX,
            Dir::NegX => Dir::X,
            Dir::Y => Dir::NegY,
            Dir::NegY => Dir::Y,
        }
    }

    pub fn as_ivec3(&self) -> IVec3 {
        match self {
            Dir::Z => IVec3::Z,
            Dir::NegZ => IVec3::NEG_Z,
            Dir::X => IVec3::X,
            Dir::NegX => IVec3::NEG_X,
            Dir::Y => IVec3::Y,
            Dir::NegY => IVec3::NEG_Y,
        }
    }

    pub fn as_rotation(&self) -> Quat {
        // use f32::consts::FRAC_1_SQRT_2 as F_1_S_2;
        match self {
            Dir::Z => Isometry3d::default().looking_to(Dir3::Z, Dir3::Y).rotation,
            Dir::NegZ => Isometry3d::default().looking_to(Dir3::NEG_Z, Dir3::Y).rotation,
            Dir::X => Isometry3d::default().looking_to(Dir3::X, Dir3::Y).rotation,
            Dir::NegX => Isometry3d::default().looking_to(Dir3::NEG_X, Dir3::Y).rotation,
            Dir::Y => Isometry3d::default().looking_to(Dir3::Y, Dir3::NEG_Z).rotation,
            Dir::NegY => Isometry3d::default().looking_to(Dir3::NEG_Y, Dir3::Z).rotation,
        }
    }

    pub fn as_dir3(&self) -> Dir3 {
        match self {
            Dir::Z => Dir3::Z,
            Dir::NegZ => Dir3::NEG_Z,
            Dir::X => Dir3::X,
            Dir::NegX => Dir3::NEG_X,
            Dir::Y => Dir3::Y,
            Dir::NegY => Dir3::NEG_Y,
        }
    }
}

#[derive(Copy, Clone, Debug, Reflect, Serialize, Deserialize)]
pub struct TileData {
    pub tile_type: TileType,
}

impl TileData {
    pub fn covers_dir(&self, _dir: &Dir) -> bool {
        match self.tile_type {
            TileType::Cube(_) => true,
        }
    }

    fn get_tile(&self, face: TileFace) -> Option<u32> {
        match (self.tile_type, face) {
            (TileType::Cube(tiles), TileFace::Cube(dir)) => Some(tiles[dir as usize]),
            (TileType::Cube(_), TileFace::InfinitePlane(_)) => None,
        }
    }
}

#[derive(Clone, Copy, Debug, Reflect, Serialize, Deserialize)]
pub enum TileType {
    Cube([u32; 6]),
}

impl TileType {
    pub fn default_cube() -> Self {
        Self::Cube([0; 6])
    }
}
