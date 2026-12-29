//! A simple example to show how to spawn an infinite grid.
//!
//! Infinite grids are useful as the ground plane in editor-like applications,
//! as they provide a consistent reference for the orientation of objects
//! and an evenly spaced grid to judge relative scale.

mod file;
mod scene;
mod tilemap;

use std::{assert_matches, sync::Arc};

use bevy::{
    asset::AssetMut, camera::{ImageRenderTarget, RenderTarget, ScalingMode, visibility::RenderLayers}, color::palettes::{css::{BLUE, GREEN, RED}, tailwind::{GRAY_400, GRAY_500, GRAY_700, GREEN_500, RED_800}}, dev_tools::infinite_grid::{InfiniteGrid, InfiniteGridPlugin, InfiniteGridSettings}, ecs::template::{EntityTemplate, TemplateContext}, feathers::{
        FeathersPlugins,
        controls::{ButtonVariant, FeathersButton, FeathersSlider},
        dark_theme::create_dark_theme,
        display::caption,
        theme::UiTheme,
    }, image::TRANSPARENT_IMAGE_HANDLE, input::mouse::{AccumulatedMouseMotion, AccumulatedMouseScroll}, math::NormedVectorSpace, picking::backend::{
        HitData, HitDataExtra, PointerHits,
        ray::{RayId, RayMap},
    }, platform::collections::{HashMap, HashSet, hash_map::Entry}, prelude::*, render::render_resource::TextureFormat, ui::debug::print_ui_layout_tree, ui_widgets::{Activate, SliderValue, ValueChange}, window::CursorIcon,
};
use serde::{Deserialize, Serialize};
use tiny_bail::{or_continue_quiet, or_return, or_return_quiet};

use crate::{
    TileFace::InfinitePlane, file::{FileDialogPlugin, FileLoaded, FileSaved, LoadFile, SaveFile}, scene::{EditorScene, History, NewScene, SceneAsset, SceneLoadState, ScenePlugin, TilemapRedo, TilemapUndo}, tilemap::{Dir, TileData, TileType, Tilemap, TilemapAsset, TilemapCollision, TilemapPlugin, TilesetAsset, tilemap_coord_to_center},
};

const VIEWPORT_RENDER_LAYER: RenderLayers = RenderLayers::layer(0);
const SHAPE_RENDER_LAYER: RenderLayers = RenderLayers::layer(1);

fn main() {
    App::new()
        .add_plugins((
            DefaultPlugins
                .set(ImagePlugin::default_nearest())
                .set(AssetPlugin {
                    unapproved_path_mode: bevy::asset::UnapprovedPathMode::Allow,
                    ..default()
                }),
            InfiniteGridPlugin,
            TilemapPlugin,
            ScenePlugin,
            FeathersPlugins,
            FileDialogPlugin,
        ))
        .add_systems(Startup, setup_system)
        .add_systems(
            Update,
            (
                ToolButtons::keyboard_tool,
                mouse_move_system,
                // place_system,
                update_grid,
                keyboard_funcs,
                // regenerate_dirty_tilemaps,
                update_hits,
                shape_tilemap_hits,
                draw_selection_gizmos,
                update_file_label,
                update_current_tile_view,
                update_shape_tilemap,
                sync_shape_tileset,
                TileSelections::on_tile_selection_changed,
            )
                .chain(),
        )
        .add_systems(Update, update_atlas_view)
        .insert_resource(UiTheme(create_dark_theme()))
        .init_resource::<History>()
        .init_resource::<TileSelections>()
        .insert_gizmo_config(
            SelectionGizmosGroup,
            GizmoConfig {
                render_layers: VIEWPORT_RENDER_LAYER,
                ..default()
            },
        )
        .insert_gizmo_config(
            ShapeGizmosGroup,
            GizmoConfig {
                render_layers: SHAPE_RENDER_LAYER,
                ..default()
            },
        )
        .run();
}

#[derive(Default, Reflect, GizmoConfigGroup)]
struct SelectionGizmosGroup;

#[derive(Default, Reflect, GizmoConfigGroup)]
struct ShapeGizmosGroup;


fn observe_draw_hit_gizmos(event: On<PointerMove>, mut gizmos: Query<&mut ToolGizmos>) {
    let PointerMove {
        entity: _,
        pointer: _,
        delta: _,
        hit,
    } = event.event();

    let tile_hit = *hit.extra_as::<TileHitData>().unwrap();

    let mut gizmos = gizmos.get_mut(hit.camera).unwrap();

    // *gizmos = ToolGizmos::AddTerrain {
    //     circle_iso: Isometry3d::new(
    //         hit.position.unwrap(),
    //         Transform::default()
    //             .looking_to(hit.normal.unwrap(), Vec3::Y)
    //             .rotation,
    //     ),
    //     tile_pos: tile_hit.tile,
    //     new_tile_pos: tile_hit.tile + tile_hit.face.new_tile_offset(),
    // };

    gizmos.last_hit = Some((tile_hit.tile, tile_hit.face, hit.position.unwrap()));
}

#[derive(Debug, Component, Clone, Default)]
struct ToolGizmos {
    last_hit: Option<(IVec3, TileFace, Vec3)>,
}

fn draw_selection_gizmos(
    mut gizmos: Gizmos<SelectionGizmosGroup>,
    tool_gizmos: Single<(&ToolGizmos, &ToolState)>,
) {
    let (tool_gizmos, tool_state) = tool_gizmos.into_inner();

    let Some((tile, face, pos)) = tool_gizmos.last_hit else {
        return;
    };

    gizmos.circle(
        Isometry3d::new(
            pos,
            Transform::default()
                .looking_to(face.new_tile_offset().as_vec3(), Dir3::Y)
                .rotation,
        ),
        0.125,
        Color::WHITE,
    );

    match &*tool_state {
        ToolState::Place(_) => {
            gizmos.cube(
                Transform::from_translation(tilemap_coord_to_center(tile)),
                Color::linear_rgb(1.0, 0.0, 0.0),
            );

            gizmos.cube(
                Transform::from_translation(tilemap_coord_to_center(tile + face.new_tile_offset())),
                Color::WHITE,
            );
        }
        ToolState::TilePaint(_) => {
            let (plane, position) = face.to_primitive(tile);
            let isometry = Transform::from_translation(position).looking_to(plane.normal, Dir3::Y);
            gizmos.rect(isometry.to_isometry(), plane.half_size * 2.0, Color::WHITE);
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub enum TileFace {
    Cube(Dir),
    // TODO: Replace with better plane normal
    InfinitePlane(IVec3),
    // Slope
    // Corner
}

impl TileFace {
    pub fn new_tile_offset(&self) -> IVec3 {
        match self {
            Self::Cube(cube) => cube.as_ivec3(),
            Self::InfinitePlane(normal) => *normal,
        }
    }

    fn active_plane(&self, tile: IVec3) -> ActivePlane {
        match *self {
            TileFace::Cube(cube_tile_face) => {
                let normal = cube_tile_face.as_ivec3();
                let depth = tile.dot(normal) + 1;
                ActivePlane { depth, normal }
            }
            InfinitePlane(normal) => {
                let depth = tile.dot(normal) + 1;
                ActivePlane { depth, normal }
            }
        }
    }

    fn to_primitive(&self, tile: IVec3) -> (Plane3d, Vec3) {
        match *self {
            TileFace::Cube(cube_tile_face) => {
                let normal = cube_tile_face.as_ivec3().as_vec3();
                let tile_position = tilemap_coord_to_center(tile) + normal * 0.5;
                (
                    Plane3d {
                        normal: Dir3::new_unchecked(normal),
                        half_size: Vec2::splat(0.5),
                    },
                    tile_position,
                )
            }
            InfinitePlane(normal) => {
                let normal = normal.as_vec3();
                let tile_position = tilemap_coord_to_center(tile) + normal * 0.5;
                (
                    Plane3d {
                        normal: Dir3::new_unchecked(normal),
                        half_size: Vec2::splat(0.5),
                    },
                    tile_position,
                )
            }
        }
    }

    fn tile_id(&self) -> Option<u8> {
        match *self {
            TileFace::Cube(cube_tile_face) => Some(cube_tile_face as u8),
            TileFace::InfinitePlane(_) => None,
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct TileHitData {
    pub tile: IVec3,
    pub face: TileFace,
}
impl TileHitData {
    fn active_plane(&self) -> ActivePlane {
        self.face.active_plane(self.tile)
    }
}

impl From<TileHitData> for Option<Arc<dyn HitDataExtra>> {
    fn from(value: TileHitData) -> Self {
        Some(Arc::new(value))
    }
}

fn update_hits(
    ray_map: Res<RayMap>,
    mut output_messages: MessageWriter<PointerHits>,
    camera: Query<(&Camera, &mut ToolState)>,
    tilemap: Single<(Entity, &TilemapCollision), With<MainTilemap>>,
    grid: Single<Entity, (With<InfiniteGrid>, Without<ActiveGrid>)>,
    active_grid: Single<Entity, (With<InfiniteGrid>, With<ActiveGrid>)>,
) {
    let (tilemap_entity, tilemap) = tilemap.into_inner();
    for (&ray_id, &ray) in ray_map.iter() {
        let (camera, selection_state) = or_continue_quiet!(camera.get(ray_id.camera));

        let pick = match &*selection_state {
            ToolState::TilePaint(_) | ToolState::Place(PlaceState::None) => {
                if let Some(hit) = tilemap.ray_intersection(ray) {
                    Some((
                        tilemap_entity,
                        HitData {
                            camera: ray_id.camera,
                            depth: hit.time_of_impact,
                            position: Some(ray.get_point(hit.time_of_impact)),
                            normal: Some(hit.hit_normal),
                            extra: TileHitData {
                                tile: hit.tile,
                                face: hit.face,
                            }
                            .into(),
                        },
                    ))
                } else {
                    ray.intersect_plane(Vec3::ZERO, InfinitePlane3d { normal: Dir3::Y })
                        .map(|time_of_impact| {
                            let tile = (ray.get_point(time_of_impact) - Dir3::Y * 0.01)
                                .floor()
                                .as_ivec3();
                            (
                                *grid,
                                HitData {
                                    camera: ray_id.camera,
                                    depth: time_of_impact,
                                    position: Some(ray.get_point(time_of_impact)),
                                    normal: Some(Vec3::Y),
                                    extra: TileHitData {
                                        tile,
                                        face: TileFace::InfinitePlane(IVec3::Y),
                                    }
                                    .into(),
                                },
                            )
                        })
                }
            }
            ToolState::Place(PlaceState::Adding { active_plane, .. })
            | ToolState::Place(PlaceState::Removing { active_plane, .. }) => active_plane
                .ray_intersection(ray, ray_id)
                .map(|hit| (*active_grid, hit)),
        };

        output_messages.write(PointerHits {
            pointer: ray_id.pointer,
            picks: Vec::from(pick.as_slice()),
            order: camera.order as f32,
        });
    }
}

fn keyboard_funcs(
    tilemap_entity: Single<(Entity, &Tilemap), With<MainTilemap>>,
    input: Res<ButtonInput<KeyCode>>,
    mut commands: Commands,
) {

    if input.pressed(KeyCode::ControlLeft) && input.just_pressed(KeyCode::KeyE) {
        println!("todo: export");
        // if let Some(scene_path) = editor_data.scene_path() {
        //     tilemap_entity.1.data.export(
        //         Path::new("tilemap/tilemap.gltf"),
        //         scene_path.parent().unwrap(),
        //     );
        // } else {
        //     tilemap_entity.1.data.export(
        //         Path::new("tilemap/tilemap.gltf"),
        //         current_dir().unwrap().as_path(),
        //     );
        // }
    }

    if input.pressed(KeyCode::ControlLeft) && input.just_pressed(KeyCode::KeyZ) {
        if !input.pressed(KeyCode::ShiftLeft) {
            commands.entity(tilemap_entity.0).queue(History::undo());
        } else {
            commands.entity(tilemap_entity.0).queue(History::redo());
        }
    }

    if input.just_pressed(KeyCode::KeyP) {
        commands.queue(|w: &mut World| { print_ui_layout_tree(w); });
    }
}

#[derive(Debug, Clone, Copy)]
pub struct ActivePlane {
    pub depth: i32,
    pub normal: IVec3,
}

impl ActivePlane {
    pub fn ray_intersection(&self, ray: Ray3d, ray_id: RayId) -> Option<HitData> {
        let origin = self.depth * self.normal;

        ray.intersect_plane(
            origin.as_vec3(),
            InfinitePlane3d {
                normal: Dir3::new(self.normal.as_vec3()).unwrap(),
            },
        )
        .map(|time_of_impact| {
            let point = ray.get_point(time_of_impact) - self.normal.as_vec3() * 0.01;

            let tile = point.floor().as_ivec3();
            HitData {
                camera: ray_id.camera,
                depth: time_of_impact,
                position: Some(ray.get_point(time_of_impact)),
                normal: Some(self.normal.as_vec3()),
                extra: TileHitData {
                    tile,
                    face: InfinitePlane(self.normal),
                }
                .into(),
            }
        })
    }
}

#[derive(Resource, Clone, Debug, Serialize, Deserialize, Reflect)]
pub struct TileSelections {
    pub shape_selection: ShapeSelection,
    pub cube: [u32; 6],
    pub tile: u32,
    pub tool: ToolSelection,
}

impl Default for TileSelections {
    fn default() -> Self {
        Self {
            shape_selection: ShapeSelection::Cube,
            cube: [0; 6],
            tile: 0,
            tool: ToolSelection::Place,
        }
    }
}

impl TileSelections {
    pub fn on_tile_selection_changed(
        selections: Res<TileSelections>,
        tool_state: Single<&mut ToolState>,
        mut history: ResMut<History>,
        mut tool_variants: Query<(&mut ButtonVariant, &ToolButton)>,
    ) {
        if !selections.is_changed() {
            return;
        }

        let mut tool_state = tool_state.into_inner();

        for (mut variant, tool_button) in tool_variants.iter_mut() {
            *variant = if tool_button.0 == selections.tool {
                ButtonVariant::Primary
            } else {
                ButtonVariant::Normal
            }
        }

        tool_state.finalize(&mut history);

        match selections.tool {
            ToolSelection::Place => {
                *tool_state = ToolState::Place(PlaceState::None);
            }
            ToolSelection::TilePaint => {
                *tool_state = ToolState::TilePaint(TilePaintState::None);
            }
        }

    }

    pub fn new_tile_data(&self) -> TileData {
        match self.shape_selection {
            ShapeSelection::Cube => TileData {
                tile_type: TileType::Cube(self.cube),
            },
        }
    }

    // pub fn set_active_tool(
    //     &mut self,
    //     tool: ToolSelection,
    //     tool_state: &mut ToolState,
    //     history: &mut History,
    //     tool_variants: &mut Query<&mut ButtonVariant, With<ToolButton>>,
    //     new_tool_entity: Entity,
    // ) {
    //     if self.tool == tool {
    //         return;
    //     }

    //     for mut variant in tool_variants.iter_mut() {
    //         *variant = ButtonVariant::Normal;
    //     }
    //     *tool_variants.get_mut(new_tool_entity).unwrap() = ButtonVariant::Primary;

    //     self.tool = tool;

    //     tool_state.finalize(history);

    //     match self.tool {
    //         ToolSelection::Place => {
    //             *tool_state = ToolState::Place(PlaceState::None);
    //         }
    //         ToolSelection::TilePaint => {
    //             *tool_state = ToolState::TilePaint(TilePaintState::None);
    //         }
    //     }
    // }

    // pub fn set(
    //     &mut self,
    //     selections: Self,
    //     tool_state: &mut ToolState,
    //     tool_variants: &mut Query<(&mut ButtonVariant, &ToolButton)>,
    // ) {
    //     for (mut variant, tool_button) in tool_variants.iter_mut() {
    //         *variant = if tool_button.0 == selections.tool {
    //             ButtonVariant::Primary
    //         } else {
    //             ButtonVariant::Normal
    //         }
    //     }

    //     match selections.tool {
    //         ToolSelection::Place => {
    //             *tool_state = ToolState::Place(PlaceState::None);
    //         }
    //         ToolSelection::TilePaint => {
    //             *tool_state = ToolState::TilePaint(TilePaintState::None);
    //         }
    //     }

    //     *self = selections;
    // }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, Reflect)]
pub enum ShapeSelection {
    #[default]
    Cube,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Reflect)]
pub enum ToolSelection {
    #[default]
    Place,
    TilePaint,
}

#[derive(Default, Clone, Debug)]
pub enum PlaceState {
    #[default]
    None,
    Adding {
        active_plane: ActivePlane,
        diff: AddingDiff,
    },
    Removing {
        active_plane: ActivePlane,
        diff: RemovingDiff,
    },
}

#[derive(Component, Clone, Debug)]
pub enum ToolState {
    Place(PlaceState),
    TilePaint(TilePaintState),
}

impl Default for ToolState {
    fn default() -> Self {
        Self::Place(PlaceState::default())
    }
}

impl ToolState {
    pub fn finalize(&mut self, history: &mut History) {
        match self {
            ToolState::Place(place_state) => {
                match core::mem::replace(place_state, PlaceState::None) {
                    PlaceState::None => return,
                    PlaceState::Adding {
                        active_plane: _,
                        diff,
                    } => {
                        history.queue(Box::new(diff));
                    }
                    PlaceState::Removing {
                        active_plane: _,
                        diff,
                    } => {
                        history.queue(Box::new(diff));
                    }
                }
            }
            ToolState::TilePaint(tile_paint_state) => {
                match core::mem::replace(tile_paint_state, TilePaintState::None) {
                    TilePaintState::None => return,
                    TilePaintState::Painting(painting_diff) => {
                        if !painting_diff.inserted.is_empty() {
                            history.queue(Box::new(painting_diff));
                        }
                    }
                }
            }
        }
    }
}

#[derive(Debug, Clone)]
pub enum TilePaintState {
    None,
    Painting(PaintingDiff),
}

#[derive(Debug, Clone, Reflect, Serialize, Deserialize)]
pub struct PaintingDiff {
    face: u32,
    inserted: HashMap<(IVec3, u8), u32>,
}

#[typetag::serde]
impl TilemapUndo for PaintingDiff {
    fn undo(self: Box<Self>, mut tilemap: AssetMut<'_, TilemapAsset>, _tilemap_world: EntityWorldMut) -> Box<dyn TilemapRedo> {
        // let tilemap = &mut *tilemap_world.get_mut::<Tilemap>().unwrap();

        for (&(pos, tile), &tile_idx) in self.inserted.iter() {
            let _ = tilemap.set_tile(pos, tile, tile_idx);
        }

        self
    }

    fn clone_dyn(&self) -> Box<dyn TilemapUndo> {
        Box::new(self.clone())
    }
}

#[typetag::serde]
impl TilemapRedo for PaintingDiff {
    fn redo(self: Box<Self>, mut tilemap: AssetMut<'_, TilemapAsset>, _tilemap_world: EntityWorldMut) -> Box<dyn TilemapUndo> {
        // let tilemap = &mut *tilemap_world.get_mut::<Tilemap>().unwrap();

        for (&(pos, tile), _) in self.inserted.iter() {
            let _ = tilemap.set_tile(pos, tile, self.face);
        }

        self
    }

    fn clone_dyn(&self) -> Box<dyn TilemapRedo> {
        Box::new(self.clone())
    }
}

#[derive(Debug, Clone, Reflect, Serialize, Deserialize)]
pub struct AddingDiff {
    tile: TileData,
    added: HashSet<IVec3>,
    inserted: HashMap<IVec3, TileData>,
}

#[typetag::serde]
impl TilemapUndo for AddingDiff {
    fn undo(self: Box<Self>, mut tilemap: AssetMut<'_, TilemapAsset>, _tilemap_world: EntityWorldMut) -> Box<dyn TilemapRedo> {
        // let tilemap = &mut *tilemap_world.get_mut::<Tilemap>().unwrap();

        for &pos in self.added.iter() {
            let _ = tilemap.remove_at(pos);
        }

        for (&pos, &tile) in self.inserted.iter() {
            let _ = tilemap.insert(pos, tile);
        }

        self
    }

    fn clone_dyn(&self) -> Box<dyn TilemapUndo> {
        Box::new(self.clone())
    }
}

#[typetag::serde]
impl TilemapRedo for AddingDiff {
    fn redo(self: Box<Self>, mut tilemap: AssetMut<'_, TilemapAsset>, _tilemap_world: EntityWorldMut) -> Box<dyn TilemapUndo> {
        // let tilemap = &mut *tilemap_world.get_mut::<Tilemap>().unwrap();

        for &pos in self.added.iter() {
            tilemap.insert(pos, self.tile);
        }

        for (&pos, _) in self.inserted.iter() {
            tilemap.insert(pos, self.tile);
        }

        self
    }

    fn clone_dyn(&self) -> Box<dyn TilemapRedo> {
        Box::new(self.clone())
    }
}

#[derive(Debug, Clone, Reflect, Serialize, Deserialize)]
pub struct RemovingDiff(HashMap<IVec3, TileData>);

#[typetag::serde]
impl TilemapUndo for RemovingDiff {
    fn undo(self: Box<Self>, mut tilemap: AssetMut<'_, TilemapAsset>, _tilemap_world: EntityWorldMut) -> Box<dyn TilemapRedo> {
        // let tilemap = &mut *tilemap_world.get_mut::<Tilemap>().unwrap();

        for (&pos, &tile) in self.0.iter() {
            tilemap.insert(pos, tile);
        }

        self
    }

    fn clone_dyn(&self) -> Box<dyn TilemapUndo> {
        Box::new(self.clone())
    }
}

#[typetag::serde]
impl TilemapRedo for RemovingDiff {
    fn redo(self: Box<Self>, mut tilemap: AssetMut<'_, TilemapAsset>, _tilemap_world: EntityWorldMut) -> Box<dyn TilemapUndo> {
        // let tilemap = tilemap_world.get::<Tilemap>().unwrap().0.clone();

        // let mut tilemaps = tilemap_world.resource_mut::<Assets<TilemapAsset>>();

        // let mut tilemap = tilemaps.get_mut(&tilemap).unwrap();

        for (&pos, _) in self.0.iter() {
            tilemap.remove_at(pos);
        }

        self
    }

    fn clone_dyn(&self) -> Box<dyn TilemapRedo> {
        Box::new(self.clone())
    }
}

#[derive(Component)]
struct ActiveGrid;

fn on_drag_active_grid(
    e: On<PointerMove>,
    tilemap: Single<&Tilemap, With<MainTilemap>>,
    mut tool_state: Query<&mut ToolState>,
    tile_selections: Res<TileSelections>,
    mut tilemaps: ResMut<Assets<TilemapAsset>>,
) {
    let PointerMove {
        entity: _,
        pointer: _,
        hit,
        delta: _,
    } = &*e;

    let mut tilemap = or_return_quiet!(tilemaps.get_mut(&tilemap.0));

    let tile_hit = *hit.extra_as::<TileHitData>().unwrap();

    let mut selection_state = tool_state.get_mut(hit.camera).unwrap();

    match &mut *selection_state {
        ToolState::TilePaint(_) => {}
        ToolState::Place(PlaceState::None) => {}
        ToolState::Place(PlaceState::Adding {
            active_plane: _,
            diff,
        }) => {
            let new_tile_pos = tile_hit.tile + tile_hit.face.new_tile_offset();

            if diff.added.contains(&new_tile_pos) {
                return;
            }

            let Entry::Vacant(entry) = diff.inserted.entry(new_tile_pos) else {
                return;
            };

            let old_tile = tilemap.insert(new_tile_pos, tile_selections.new_tile_data());

            if let Some(old_tile) = old_tile {
                entry.insert(old_tile);
            } else {
                diff.added.insert(new_tile_pos);
            }
        }
        ToolState::Place(PlaceState::Removing {
            active_plane: _,
            diff,
        }) => {
            if diff.0.contains_key(&tile_hit.tile) {
                return;
            }

            if let Some(tile) = tilemap.remove_at(tile_hit.tile) {
                diff.0.insert(tile_hit.tile, tile);
            }
        }
    }
}

fn on_drag_tilemap(
    e: On<PointerMove>,
    mouse_input: Res<ButtonInput<MouseButton>>,
    tilemap: Single<&Tilemap, With<MainTilemap>>,
    mut tool_state: Query<&mut ToolState>,
    tile_selections: Res<TileSelections>,
    mut tilemaps: ResMut<Assets<TilemapAsset>>,
) {
    if !mouse_input.pressed(MouseButton::Left) {
        return;
    }

    let mut tilemap = or_return_quiet!(tilemaps.get_mut(&tilemap.0));

    let PointerMove {
        entity: _,
        pointer: _,
        hit,
        delta: _,
    } = &*e;

    let tile_hit = *hit.extra_as::<TileHitData>().unwrap();

    let mut tool_state = tool_state.get_mut(hit.camera).unwrap();

    match &mut *tool_state {
        ToolState::Place(_) | ToolState::TilePaint(TilePaintState::None) => {}
        ToolState::TilePaint(TilePaintState::Painting(painting)) => {
            let face_id = or_return!(tile_hit.face.tile_id());
            if let Entry::Vacant(entry) = painting.inserted.entry((tile_hit.tile, face_id)) {
                let replaced =
                    or_return!(tilemap.set_tile(tile_hit.tile, face_id, tile_selections.tile));

                entry.insert(replaced);
            }
        }
    }
}

/// On Press observer for either static grid or tilemap
fn on_press_grid_tilemap(
    e: On<PointerPress>,
    tilemap: Single<(Entity, &Tilemap), With<MainTilemap>>,
    mut tool_state: Query<&mut ToolState>,
    tile_selections: Res<TileSelections>,
    mut tilemaps: ResMut<Assets<TilemapAsset>>,
) {
    let PointerPress {
        entity: _,
        pointer: _,
        button,
        hit,
        count: _,
    } = &*e;

    let tile_hit = *hit.extra_as::<TileHitData>().unwrap();
    let (_tilemap_entity, t) = tilemap.into_inner();

    let mut tilemap = or_return_quiet!(tilemaps.get_mut(&t.0));

    let mut tool_state = tool_state.get_mut(hit.camera).unwrap();

    let active_plane = tile_hit.active_plane();

    match &mut *tool_state {
        ToolState::TilePaint(tile_paint_state) => {
            assert_matches!(tile_paint_state, TilePaintState::None);

            match tile_hit.face {
                TileFace::Cube(face) => {
                    let replaced =
                        tilemap.set_tile(tile_hit.tile, face as u8, tile_selections.tile);

                    let replaced = or_return!(replaced);

                    let diff = PaintingDiff {
                        face: tile_selections.tile,
                        inserted: HashMap::from([((tile_hit.tile, face as u8), replaced)]),
                    };

                    *tile_paint_state = TilePaintState::Painting(diff);
                }
                InfinitePlane(_) => {
                    *tile_paint_state = TilePaintState::Painting(PaintingDiff {
                        face: tile_selections.tile,
                        inserted: HashMap::new(),
                    })
                }
            }
        }
        ToolState::Place(place_state) => {
            assert_matches!(place_state, PlaceState::None);

            match button {
                PointerButton::Primary => {
                    let new_tile = tile_hit.tile + tile_hit.face.new_tile_offset();

                    let tile_data = tile_selections.new_tile_data();

                    let old_tile = tilemap.insert(new_tile, tile_data);

                    let diff = if let Some(old_tile) = old_tile {
                        AddingDiff {
                            tile: tile_data,
                            added: HashSet::new(),
                            inserted: HashMap::from([(new_tile, old_tile)]),
                        }
                    } else {
                        AddingDiff {
                            tile: tile_data,
                            added: HashSet::from([new_tile]),
                            inserted: HashMap::new(),
                        }
                    };

                    *place_state = PlaceState::Adding { active_plane, diff };
                }
                PointerButton::Secondary => {
                    let old_tile = tilemap
                        .remove_at(tile_hit.tile)
                        .map(|tile| (tile_hit.tile, tile));

                    *place_state = PlaceState::Removing {
                        active_plane,
                        diff: RemovingDiff(old_tile.into_iter().collect()),
                    };

                    info!("Remove tile and transition to Remove: {:?}", active_plane);
                }
                PointerButton::Middle => {}
            }
        }
    }
}

fn on_release_finalize(
    e: On<PointerRelease>,
    mut tool_state: Query<&mut ToolState>,
    mut history: ResMut<History>,
) {
    let PointerRelease {
        entity: _,
        pointer: _,
        button: _,
        hit,
    } = &*e;

    let mut tool_state = tool_state.get_mut(hit.camera).unwrap();

    tool_state.finalize(&mut history);
}

#[derive(Component, Default, Debug, Clone, Copy)]
pub struct TilemapCamera;

#[derive(Component, Default, Debug, Clone, Copy, Reflect)]
pub struct ShapeCamera;

#[derive(Component, Clone, Copy, Debug, Default)]
pub struct CurrentFileLabel;

#[derive(Component, Clone, Copy, Debug, Default, Reflect)]
pub struct MainTilemap;

#[derive(Component, Clone, Copy, Debug, Default, Reflect)]
pub struct ShapeTilemap;

#[derive(Component, Clone, Copy, Debug, Default, Reflect)]
pub struct ShapeTilemapPivot;

fn setup_system(
    mut commands: Commands,
    window: Single<Entity, With<Window>>,
    mut scenes: ResMut<Assets<SceneAsset>>,
    mut tilemaps: ResMut<Assets<TilemapAsset>>,
) {
    // UI Camera
    commands.spawn((Camera3d::default(), Camera { order: 1, ..default() }));

    commands
        .spawn((
            // You need to spawn an entity with this component
            InfiniteGrid,
            // Optional component you can use to configure the grid
            InfiniteGridSettings::default(),
            VIEWPORT_RENDER_LAYER,
        ))
        .observe(observe_draw_hit_gizmos)
        .observe(on_press_grid_tilemap)
        .observe(on_release_finalize);

    commands
        .spawn((
            InfiniteGrid,
            ActiveGrid,
            InfiniteGridSettings {
                x_axis_color: Color::srgb(0.2, 0.2, 0.2),
                z_axis_color: Color::srgb(0.2, 0.2, 0.2),
                ..Default::default()
            },
            Visibility::Hidden,
            VIEWPORT_RENDER_LAYER,
        ))
        .observe(observe_draw_hit_gizmos)
        .observe(on_drag_active_grid)
        .observe(on_release_finalize);

    fn camera_3d() -> impl Scene {
        bsn! {
            template::<_, RenderTarget>(|ctx: &mut TemplateContext| {
                let render_image_3d = Image::new_target_texture(0, 0, TextureFormat::Rgba8UnormSrgb, None);
                let render_image_3d_handle = ctx.resource_mut::<Assets<Image>>()
                    .add(render_image_3d);

                Ok(RenderTarget::Image(ImageRenderTarget { handle: render_image_3d_handle, scale_factor: 1.0 }))
            })
            Camera3d::default()
            Camera {
                order: -1,
            }
            VIEWPORT_RENDER_LAYER
            ToolState::default()
            ToolGizmos::default()
            TilemapCamera
            Transform::from_xyz(0.0, 15.0, 15.0)
                .with_rotation(Quat::from_rotation_x(-45.0f32.to_radians()))
        }
    }

    fn camera_shape_editor() -> impl Scene {
        bsn! {
            template::<_, RenderTarget>(|ctx: &mut TemplateContext| {
                let render_image_3d = Image::new_target_texture(0, 0, TextureFormat::Rgba8UnormSrgb, None);
                let render_image_3d_handle = ctx.resource_mut::<Assets<Image>>()
                    .add(render_image_3d);

                Ok(RenderTarget::Image(ImageRenderTarget { handle: render_image_3d_handle, scale_factor: 1.0 }))
            })
            Camera3d::default()
            Camera {
                order: -1,
            }
            Projection::from(OrthographicProjection {
                scaling_mode: ScalingMode::FixedVertical {
                    viewport_height: 2.5,
                },
                ..OrthographicProjection::default_3d()
            })
            SHAPE_RENDER_LAYER
            ShapeCamera
            Transform::from_translation(Vec3::new(0.0, 2.5, 2.5) + tilemap_coord_to_center(IVec3::ZERO))
                .with_rotation(Quat::from_rotation_x(-45.0f32.to_radians()))
            // AmbientLight {
            //     brightness: 1500.0
            // }
        }
    }

    fn shape_editor_scn() -> impl Scene {
        bsn! {
            #ShapeTilemapPivot
            ShapeTilemapPivot
            Transform::from_translation(Vec3::new(0.5, 0.0, 0.5))
            Visibility
            Children [
                #ShapeTilemap
                ShapeTilemap
                Transform::from_translation(Vec3::new(-0.5, 0.0, -0.5))
                template::<_, Tilemap>(|ctx: &mut TemplateContext| {
                    let mut shape_tilemap = TilemapAsset::default();
                    shape_tilemap.insert(IVec3::ZERO, TileData { tile_type: TileType::default_cube() });
                    let shape_tilemap_handle = ctx.resource_mut::<Assets<TilemapAsset>>()
                        .add(shape_tilemap);

                    Ok(Tilemap(shape_tilemap_handle))
                })
                TilemapCollision
                SHAPE_RENDER_LAYER
                on(|e: On<PointerPress>, mut tile_selections: ResMut<TileSelections>, shape_tilemap: Single<&Tilemap, With<ShapeTilemap>>, mut tilemaps: ResMut<Assets<TilemapAsset>>| {
                    let hit_data = e.hit.extra_as::<TileHitData>().unwrap();
                    let mut tilemap = tilemaps.get_mut(&shape_tilemap.0).unwrap();
                    match hit_data.face {
                        TileFace::Cube(face) => {
                            tile_selections.cube[face as usize] = tile_selections.tile;
                            tilemap.set_tile(hit_data.tile, face as u8, tile_selections.tile);
                        },
                        TileFace::InfinitePlane(_) => {
                            unreachable!();
                        }
                    }
                })
            ]
        }
    }

    commands.insert_resource(GlobalAmbientLight {
        brightness: 80.0,
        ..default()
    });

    // illuminace value determined from testing to match original textures
    commands.spawn((
        DirectionalLight {
            illuminance: 5000.0,
            shadow_maps_enabled: true,
            ..default()
        },
        Transform::from_rotation(Quat::from_euler(
            EulerRot::YXZ,
            -30.0f32.to_radians(),
            -45.0f32.to_radians(),
            0.0,
        )),
        VIEWPORT_RENDER_LAYER,
    ));

    commands.spawn((
        DirectionalLight {
            illuminance: 5000.0,
            shadow_maps_enabled: false,
            ..default()
        },
        Transform::from_rotation(Quat::from_euler(
            EulerRot::YXZ,
            -30.0f32.to_radians(),
            -45.0f32.to_radians(),
            0.0,
        )),
        SHAPE_RENDER_LAYER,
    ));

    commands.entity(*window).insert(CursorIcon::default());

    let new_scene = scenes.add(SceneAsset {
        tilemap: tilemaps.add(TilemapAsset::default()),
        ..default()
    });

    commands.spawn_scene_list(bsn_list! {
        @EditorScene(new_scene)
        --
        #Camera3d
        @camera_3d()
        --
        #CameraShapeEditor
        @camera_shape_editor()
        --
        @shape_editor_scn()
        --
        #Root
        Node {
            position_type: PositionType::Absolute,
            left: Val::Px(0.0),
            top: Val::Px(0.0),
            right: Val::Px(0.0),
            bottom: Val::Px(0.0),
            flex_direction: FlexDirection::Column,
        }
        Children [
            #Header
            Node {
                width: Val::Percent(100.0),
                height: Val::Px(48.0),
                padding: px(4.0),

                flex_direction: FlexDirection::Row,
                align_items: AlignItems::Center,
                justify_content: JustifyContent::Start,
                // column_gap: Val::Px(16.0),
            }
            BackgroundColor(Color::srgb_u8(76, 70, 66))
            Children [
                Node {
                    position_type: PositionType::Absolute,
                    width: percent(100.0),
                    // height: percent(100.0),
                    align_self: AlignSelf::Center,
                }
                Text::new("New Scene")
                TextLayout::justify(Justify::Center)
                CurrentFileLabel
                --
                @FeathersButton {
                    @caption: bsn! { @caption("New") }
                }
                on(|_: On<Activate>, mut commands: Commands| {
                    commands.trigger(NewScene);
                })
                --
                @FeathersButton {
                    @caption: bsn! { @caption("Open") }
                }
                on(|_: On<Activate>, tilemap_entity: Single<Entity, With<Tilemap>>, mut commands: Commands| {
                    commands.entity(*tilemap_entity).trigger(LoadFile::new(ScenePlugin::LOAD_SAVE_SCENE_SETTINGS));
                })
                --
                @FeathersButton {
                    @caption: bsn! { @caption("Save") }
                }
                on(save_button_activate)
            ]
            --
            Node {
                width: Val::Percent(100.0),
                flex_grow: 1.0,
                flex_direction: FlexDirection::Row,
            }
            Children [
                ViewportNode {
                    camera: Option::Some(#Camera3d)
                }
                Node {
                    height: Val::Percent(100.0),
                    flex_grow: 1.0,
                }
                Children [
                    @tile_picker()
                    --
                    @toolbar(#CameraShapeEditor)
                ]
            ]
        ]
    });


    commands.queue(EditorScene::regenerate_scene());
}

fn update_file_label(
    file_label: Single<(&mut Text, &mut TextColor), With<CurrentFileLabel>>,
    editor_scene: Single<Ref<EditorScene>>,
    load_state: Res<SceneLoadState>,
) {
    let (mut file_label, mut text_color) = file_label.into_inner();

    if editor_scene.is_changed() {
        file_label.0 = editor_scene.0.path()
            .map(|path| path.path().file_prefix().unwrap().to_string_lossy().to_string())
            .unwrap_or_else(|| String::from("New Scene"));
    }

    if load_state.is_changed() {
        text_color.0 = match load_state.is_loading() {
            false => Color::WHITE,
            true => GRAY_400.into(),
        };
    }
}

fn save_button_activate(
    _: On<Activate>,
    scene: Single<(Entity, &EditorScene)>,
    mut commands: Commands,
    mut scenes: ResMut<Assets<SceneAsset>>,
    tilemaps: Res<Assets<TilemapAsset>>,
    history: ResMut<History>,
    tile_selections: Res<TileSelections>,
    camera_entity: Single<&Transform, With<TilemapCamera>>,
) -> Result<(), BevyError> {
    let (scene_entity, scene) = scene.into_inner();

    if let Some(path) = scene.0.path() {
        let mut scene = scenes.get_mut(&scene.0).context("no backing value for editor scene asset")?;

        ScenePlugin::update_and_save(&mut scene, path.path(), &tilemaps, &camera_entity, &history, &tile_selections)?;
    } else {
        commands.entity(scene_entity).trigger(SaveFile::new(ScenePlugin::LOAD_SAVE_SCENE_SETTINGS));
    }

    Ok(())
}

pub fn tile_picker() -> impl Scene {
    bsn! {
        Name("Tile Picker")
        Node {
            position_type: PositionType::Absolute,
            top: px(16),
            right: px(16),
            width: px(200),
            border: UiRect::all(px(4)),
            border_radius: BorderRadius::all(px(4)),
            flex_direction: FlexDirection::Column,
        }
        BorderColor::all(GRAY_500)
        BackgroundColor(GRAY_700)
        Children [
            Name("Tile Picker Header")
            Node {
                flex_direction: FlexDirection::Row,
                align_items: AlignItems::Center,
                width: percent(100.0),
                height: Val::MinContent,
                flex_wrap: FlexWrap::Wrap,
            }
            Children [
                Name("New Tileset Button")
                @FeathersButton {
                    @caption: bsn! { @caption("New Tileset") }
                }
                on(|e: On<Activate>, mut commands: Commands| {
                    commands.entity(e.entity)
                        .trigger(SaveFile::new(file::FileDialogSettings {
                            name: "Tileset (.tsr)",
                            extensions: &["tsr"]
                        }));
                })
                on(|
                    e: On<FileSaved>,
                    main_tilemap: Single<&Tilemap, With<MainTilemap>>,
                    mut tilemaps: ResMut<Assets<TilemapAsset>>,
                    asset_server: Res<AssetServer>,
                    | -> Result<(), BevyError> {

                    let new_tileset = TilesetAsset { image: Handle::default(), tile_size: UVec2::splat(1) };

                    new_tileset.save(&e.1)?;

                    let new_tileset_handle = asset_server.add_with_path(e.1.clone(), new_tileset);

                    tilemaps.get_mut(&main_tilemap.0).unwrap().tileset = new_tileset_handle;

                    Ok(())
                })
                --
                Name("Open Tileset Button")
                @FeathersButton {
                    @caption: bsn! { @caption("Open Tileset") }
                }
                on(|e: On<Activate>, mut commands: Commands| {
                    commands.entity(e.entity)
                        .trigger(LoadFile::new(file::FileDialogSettings {
                            name: "Tileset (.tsr)",
                            extensions: &["tsr"]
                        }));
                })
                on(|
                    e: On<FileLoaded>,
                    mut scene_load_state: ResMut<SceneLoadState>,
                    asset_server: Res<AssetServer>,
                    | {

                    let tileset_handle = asset_server.load(e.1.clone());

                    *scene_load_state = SceneLoadState::LoadingTileset(tileset_handle);
                })
                --
                Name("Save Tilemap Button")
                @FeathersButton {
                    @caption: bsn! { @caption("Save Tilemap") }
                }
                on(|
                    _e: On<Activate>,
                    main_tilemap: Single<&Tilemap, With<MainTilemap>>,
                    tilemaps: Res<Assets<TilemapAsset>>,
                    tilesets: Res<Assets<TilesetAsset>>,
                    | -> Result<(), BevyError> {

                    let tilemap = tilemaps.get(&main_tilemap.0).unwrap();

                    let tileset = tilesets.get(&tilemap.tileset).unwrap();



                    tileset.save(tilemap.tileset.path().context("tileset must have path")?.path())
                })
                --
                Name("Open Image Button")
                @FeathersButton {
                    @caption: bsn! { @caption("Open Image") }
                }
                on(|e: On<Activate>, mut commands: Commands| {
                    commands.entity(e.entity)
                        .trigger(LoadFile::new(file::FileDialogSettings {
                            name: "Image (.png)",
                            extensions: &["png"]
                        }));
                })
                on(|
                    e: On<FileLoaded>,
                    mut scene_load_state: ResMut<SceneLoadState>,
                    asset_server: Res<AssetServer>,
                    | {
                    let image_handle = asset_server.load(e.1.clone());
                    *scene_load_state = SceneLoadState::LoadingTilesetImage(image_handle);
                })
            ]
            --
            Name("Atlas View")
            Node {
                width: percent(100.0),
                padding: UiRect::all(px(4)),
            }
            ImageNode {
                image: TRANSPARENT_IMAGE_HANDLE
            }
            AtlasView
            on(hover_atlas_view)
            on(press_atlas_view)
            on(leave_atlas_view)
            Children [
                CurrentTileView
                Node {
                    position_type: PositionType::Absolute,
                    width: px(0),
                    height: px(0),
                }
                Outline::new(px(1), px(0), RED_800.into())
                Pickable::IGNORE
                --
                HoveredTileView
                Node {
                    position_type: PositionType::Absolute,
                    width: px(0),
                    height: px(0),
                }
                Outline::new(px(1), px(0), Color::NONE)
                Pickable::IGNORE
            ]
        ]
    }
}

#[derive(Component, Default, Clone)]
pub struct AtlasView;

#[derive(Component, Default, Clone)]
pub struct CurrentTileView;

#[derive(Component, Default, Clone)]
pub struct HoveredTileView;

fn update_atlas_view(
    main_tilemap: Single<Ref<Tilemap>, With<MainTilemap>>,
    tilesets: Res<Assets<TilesetAsset>>,
    tilemaps: Res<Assets<TilemapAsset>>,
    images: Res<Assets<Image>>,
    mut tileset_asset_events: MessageReader<AssetEvent<TilesetAsset>>,
    atlas_view: Single<(&mut ImageNode, &mut Node), With<AtlasView>>,

) {
    let (mut atlas_view, mut atlas_view_node) = atlas_view.into_inner();

    let tilemap_asset = tilemaps.get(&main_tilemap.0).unwrap();

    for e in tileset_asset_events.read() {
        if let AssetEvent::Modified { id } | AssetEvent::LoadedWithDependencies { id } = e {
            info!("tilemap modified: {id} vs {}", &tilemap_asset.tileset.id());
            if id == &tilemap_asset.tileset.id() {
                info!("Updated atlas view");
                let tileset_asset = tilesets.get(&tilemap_asset.tileset).unwrap();
                atlas_view.image = tileset_asset.image.clone();
                return;
            }
        }
    }

    if main_tilemap.is_changed() {
        let tileset_asset = or_return!(tilesets.get(&tilemap_asset.tileset));
        let image_asset = or_return!(images.get(&tileset_asset.image));

        atlas_view_node.aspect_ratio = Some(image_asset.width() as f32 / image_asset.height() as f32);
        atlas_view.image = tileset_asset.image.clone();
    }
}

fn hover_atlas_view(
    e: On<PointerMove>,
    hovered_tile_view: Single<(&mut Node, &mut Outline), With<HoveredTileView>>,
    main_tilemap: Single<&Tilemap, With<MainTilemap>>,
    tilemaps: Res<Assets<TilemapAsset>>,
    tilesets: Res<Assets<TilesetAsset>>,
    images: Res<Assets<Image>>,
) {
    let (mut hovered_tile_node, mut outline) = hovered_tile_view.into_inner();

    let tilemap = or_return!(tilemaps.get(&main_tilemap.0));
    let tileset = or_return!(tilesets.get(&tilemap.tileset));
    let image = or_return!(images.get(&tileset.image));
    let uv = e.hit.position.unwrap().xy().map(|t| t + 0.5).to_array();
    let i = tileset.iuv(image, uv);
    let uv = tileset.uv(image, i);

    hovered_tile_node.left = percent(uv[0][0] * 100.0);
    hovered_tile_node.top = percent(uv[0][1] * 100.0);
    hovered_tile_node.width = percent(100.0 * (uv[1][0] - uv[0][0]));
    hovered_tile_node.height = percent(100.0 * (uv[1][1] - uv[0][1]));

    outline.color = Color::WHITE;
}

fn press_atlas_view(
    e: On<PointerPress>,
    mut tile_selections: ResMut<TileSelections>,
    main_tilemap: Single<&Tilemap, With<MainTilemap>>,
    tilemaps: Res<Assets<TilemapAsset>>,
    tilesets: Res<Assets<TilesetAsset>>,
    images: Res<Assets<Image>>,
) {
    let tilemap = or_return!(tilemaps.get(&main_tilemap.0));
    let tileset = or_return!(tilesets.get(&tilemap.tileset));
    let image = or_return!(images.get(&tileset.image));
    let uv = e.hit.position.unwrap().xy().map(|t| t + 0.5).to_array();
    let i = tileset.iuv(image, uv);

    tile_selections.tile = i;
}

fn leave_atlas_view(
    _e: On<PointerLeave>,
    mut hovered_tile_view: Single<&mut Outline, With<HoveredTileView>>,
) {
    hovered_tile_view.color = Color::NONE;
}

fn update_current_tile_view(
    tile_selections: Res<TileSelections>,
    mut current_tile_view: Single<&mut Node, With<CurrentTileView>>,
    main_tilemap: Single<&Tilemap, With<MainTilemap>>,
    tilemaps: Res<Assets<TilemapAsset>>,
    tilesets: Res<Assets<TilesetAsset>>,
    images: Res<Assets<Image>>,
) {

    if tile_selections.is_changed() {
        let tilemap = or_return!(tilemaps.get(&main_tilemap.0));
        let tileset = or_return!(tilesets.get(&tilemap.tileset));
        let image = or_return!(images.get(&tileset.image));
        let uv = tileset.uv(&image, tile_selections.tile);

        current_tile_view.left = percent(uv[0][0] * 100.0);
        current_tile_view.top = percent(uv[0][1] * 100.0);
        current_tile_view.width = percent(100.0 * (uv[1][0] - uv[0][0]));
        current_tile_view.height = percent(100.0 * (uv[1][1] - uv[0][1]));
    }
}

fn update_shape_tilemap(
    tile_selections: Res<TileSelections>,
    shape_tilemap: Single<&Tilemap, With<ShapeTilemap>>,
    mut tilemaps: ResMut<Assets<TilemapAsset>>,
) {
    if tile_selections.is_changed() {
        let mut tilemap = tilemaps.get_mut(&shape_tilemap.0).unwrap();

        match tile_selections.shape_selection {
            ShapeSelection::Cube => {
                tilemap.insert(IVec3::ZERO, TileData { tile_type: TileType::Cube(tile_selections.cube) });
            },
        }
    }
}

fn toolbar(shape_camera_entity: EntityTemplate) -> impl Scene {
    bsn! {
        Node {
            position_type: PositionType::Absolute,
            top: px(16),
            left: px(16),
            flex_direction: FlexDirection::Column,
            align_items: AlignItems::Start,
            row_gap: px(4),
        }
        ToolButtons {
            place: #PlaceButton,
            tile_paint: #TilePaintButton,
        }
        Children [
            // Tile Preview
            Node {
                width: px(200),
                // height: px(400),
                border: UiRect::all(px(4)),
                border_radius: BorderRadius::all(px(4)),
                flex_direction: FlexDirection::Column,
                align_items: AlignItems::Center,
            }
            BorderColor::all(GRAY_500)
            BackgroundColor(GRAY_700)
            Children [
                // Shape Selection
                Node {
                    justify_content: JustifyContent::Center,
                    align_items: AlignItems::Center,
                    width: percent(100.0),
                }
                Children [
                    @FeathersButton {
                        @caption: bsn! {
                            Node {
                                // width: percent(100.0),
                                height: percent(100.0),
                            }
                            ImageNode { image: "icons/square.png" }

                        }
                    }
                ]
                --
                Node {
                    width: percent(100.0),
                    aspect_ratio: Option::Some(1.0),
                }
                ViewportNode {
                    camera: Option::Some(shape_camera_entity)
                }
                --
                @FeathersSlider {
                    @min: -180.0,
                    @max: 180.0,
                }
                SliderValue(0.0)
                Node {
                    flex_grow: 0.0,
                    width: percent(100.0),
                }
                on(|
                    value: On<ValueChange<f32>>,
                    mut commands: Commands,
                    mut shape_tilemap_camera: Single<&mut Transform, With<ShapeCamera>>,
                    // mut shape_tilemap: Single<&mut Transform, With<ShapeTilemapPivot>>
                    | {
                    let value_round = (value.value / 15.0).round() * 15.0;
                    let translation = Dir2::from_angle((value_round + 90.0).to_radians()).extend(1.0).xzy() * 3.0;
                    **shape_tilemap_camera = Transform::from_translation(translation + Vec3::splat(0.5))
                        .looking_at(Vec3::splat(0.5), Vec3::Y);
                    commands.entity(value.source)
                        .insert(SliderValue(value_round));
                })
            ]
            --
            #PlaceButton
            @FeathersButton {
                @caption: bsn! {
                    Node {
                        height: percent(100.0),
                    }
                    ImageNode {
                        image: "icons/cube.png"
                    }
                }
                @variant: ButtonVariant::Primary,
            }
            Node {
                padding: UiRect::all(px(4.0)),
                aspect_ratio: Option::Some(1.0),
            }
            ToolButton(ToolSelection::Place)
            on(activate_tool_button)
            --
            #TilePaintButton
            @FeathersButton {
                @caption: bsn! {
                    Node {
                        height: percent(100.0),
                    }
                    ImageNode {
                        image: "icons/brush.png"
                    }
                }
            }
            Node {
                padding: UiRect::all(px(4.0)),
                aspect_ratio: Option::Some(1.0),
            }
            ToolButton(ToolSelection::TilePaint)
            on(activate_tool_button)
        ]
    }
}

fn activate_tool_button(
    e: On<Activate>,
    tool_button: Query<&ToolButton>,
    mut tile_selections: ResMut<TileSelections>,
) {
    let tool_selection = or_return!(tool_button.get(e.entity)).0;
    tile_selections.tool = tool_selection;
}

#[derive(Component, Debug, Clone, Default, Reflect)]
pub struct ToolButton(pub ToolSelection);

#[derive(Component, Debug, Clone, FromTemplate)]
pub struct ToolButtons {
    pub place: Entity,
    pub tile_paint: Entity,
}

impl ToolButtons {
    pub fn keyboard_tool(
        tool_buttons: Query<&ToolButtons>,
        input: Res<ButtonInput<KeyCode>>,
        mut commands: Commands,
    ) {
        if input.just_pressed(KeyCode::Digit1) {
            for tools in tool_buttons.iter() {
                commands
                    .entity(tools.place)
                    .trigger(|entity| Activate { entity });
            }
        }

        if input.just_pressed(KeyCode::Digit2) {
            for tools in tool_buttons.iter() {
                commands
                    .entity(tools.tile_paint)
                    .trigger(|entity| Activate { entity });
            }
        }
    }
}

pub fn intersect_plane_full(
    ray: &Ray3d,
    plane_origin: Vec3,
    plane: InfinitePlane3d,
) -> Option<f32> {
    let denominator = plane.normal.dot(*ray.direction);
    if ops::abs(denominator) <= f32::EPSILON {
        return None;
    }
    let distance = (plane_origin - ray.origin).dot(*plane.normal) / denominator;
    return Some(distance);
}

// fn keyboard_move_system

fn mouse_move_system(
    camera: Single<(&mut Transform, &Camera, &GlobalTransform), With<ToolState>>,
    key_input: Res<ButtonInput<KeyCode>>,
    mouse_input: Res<ButtonInput<MouseButton>>,
    accumulated_mouse_motion: Res<AccumulatedMouseMotion>,
    accumulated_mouse_scroll: Res<AccumulatedMouseScroll>,
    time: Res<Time>,
) {
    let (mut camera_transform, _camera, _camera_gb_transform) = camera.into_inner();

    if !key_input.pressed(KeyCode::Space) {
        // **cursor_options = CursorIcon::System(bevy::window::SystemCursorIcon::Default);
        return;
    }
    // **cursor_options = CursorIcon::System(bevy::window::SystemCursorIcon::AllScroll);

    // cursor_options.grab_mode = bevy::window::CursorGrabMode::None;

    let mut move_speed = 0.02;
    let mut rotate_speed = 2.0;
    let mut scroll_speed = 4.0;
    if key_input.pressed(KeyCode::ShiftLeft) {
        move_speed *= 2.0;
        rotate_speed *= 2.0;
        scroll_speed *= 2.0;
    }

    let forward = camera_transform
        .forward()
        .as_vec3()
        .with_y(0.0)
        .normalize_or_zero();
    let right = camera_transform
        .right()
        .as_vec3()
        .with_y(0.0)
        .normalize_or_zero();

    let mut translation = Vec3::ZERO;
    if key_input.pressed(KeyCode::KeyA) {
        translation -= right;
    }
    if key_input.pressed(KeyCode::KeyD) {
        translation += right;
    }
    if key_input.pressed(KeyCode::KeyW) {
        translation += forward;
    }
    if key_input.pressed(KeyCode::KeyS) {
        translation -= forward;
    }

    camera_transform.translation += 20.0 * time.delta_secs() * translation.normalize_or_zero();

    // if mouse_input.pressed(MouseButton::Middle) {
    //     camera_transform.translation += 0.01 * (accumulated_mouse_motion.delta.y * forward - accumulated_mouse_motion.delta.x * right);
    // }

    if key_input.pressed(KeyCode::Numpad4) {
        camera_transform.rotate_y(-rotate_speed * time.delta_secs());
    }
    if key_input.pressed(KeyCode::Numpad5) {
        camera_transform.rotate_y(rotate_speed * time.delta_secs());
    }

    // Zoom
    {
        let mut delta = accumulated_mouse_scroll.delta;
        if key_input.pressed(KeyCode::Equal) {
            delta.y += 10.0 * time.delta_secs();
        }
        if key_input.pressed(KeyCode::Minus) {
            delta.y -= 10.0 * time.delta_secs();
        }

        let forward = camera_transform.forward();
        camera_transform.translation += forward * delta.y * scroll_speed;
        camera_transform.translation.y = camera_transform.translation.y.max(5.0);
    }

    if mouse_input.pressed(MouseButton::Middle) {
        camera_transform.translation += move_speed
            * (accumulated_mouse_motion.delta.y * forward
                - accumulated_mouse_motion.delta.x * right);
    }

    // if mouse_input.just_pressed(MouseButton::Middle) {
    //     cursor_options.visible = false;
    //     cursor_options.grab_mode = bevy::window::CursorGrabMode::Locked;
    // }
    // if mouse_input.just_released(MouseButton::Middle) {
    //     cursor_options.visible = true;
    //     cursor_options.grab_mode = bevy::window::CursorGrabMode::None;
    // }
    // TODO: Rotate around center of screen

    let mut rotation = 0.0;
    if key_input.pressed(KeyCode::KeyQ) {
        rotation += 90.0f32.to_radians() * time.delta_secs();
    }
    if key_input.pressed(KeyCode::KeyE) {
        rotation -= 90.0f32.to_radians() * time.delta_secs();
    }
    camera_transform.rotate_y(rotation);

    if key_input.just_pressed(KeyCode::Numpad2) {
        camera_transform.rotation = Quat::from_rotation_x(-45.0f32.to_radians());
    } else if key_input.just_pressed(KeyCode::Numpad1) {
        camera_transform.rotation = Quat::from_euler(
            EulerRot::YXZ,
            45.0f32.to_radians(),
            -45.0f32.to_radians(),
            0.0,
        );
    } else if key_input.just_pressed(KeyCode::Numpad3) {
        camera_transform.rotation = Quat::from_euler(
            EulerRot::YXZ,
            -45.0f32.to_radians(),
            -45.0f32.to_radians(),
            0.0,
        );
    }
}

fn update_grid(
    mut active_grid: Single<(&mut Transform, &mut Visibility), With<ActiveGrid>>,
    selection_state: Single<&ToolState>,
) {
    let active_plane = match &*selection_state {
        ToolState::TilePaint(_) | ToolState::Place(PlaceState::None) => None,
        ToolState::Place(PlaceState::Adding { active_plane, .. }) => Some(*active_plane),
        ToolState::Place(PlaceState::Removing { active_plane, .. }) => Some(*active_plane),
    };

    match active_plane {
        None => {
            *active_grid.1 = Visibility::Hidden;
        }
        Some(ActivePlane { depth, normal }) => {
            *active_grid.1 = Visibility::Inherited;
            *active_grid.0 = Transform::from_translation((depth * normal).as_vec3())
                .looking_to(Vec3::Y, normal.as_vec3());
            if (Vec3::Y - normal.as_vec3()).norm_squared() < 1e-3 {
                active_grid.0.rotation = Quat::IDENTITY;
            }
        }
    }
}

fn sync_shape_tileset(
    shape_tilemap: Single<&Tilemap, With<ShapeTilemap>>,
    main_tilemap: Single<&Tilemap, With<MainTilemap>>,
    mut tilemaps: ResMut<Assets<TilemapAsset>>,
) {
    let shape_tilemap_asset = or_return!(tilemaps.get(&shape_tilemap.0));
    let main_tilemap_asset = or_return!(tilemaps.get(&main_tilemap.0));
    if shape_tilemap_asset.tileset != main_tilemap_asset.tileset {
        let tileset = main_tilemap_asset.tileset.clone();
        or_return!(tilemaps.get_mut(&shape_tilemap.0)).tileset = tileset;
    }
}

fn shape_tilemap_hits(
    ray_map: Res<RayMap>,
    shape_tilemap: Single<(Entity, &TilemapCollision), With<ShapeTilemap>>,
    shape_camera: Single<(Entity, &Camera), With<ShapeCamera>>,
    mut output_messages: MessageWriter<PointerHits>,
    mut gizmos: Gizmos<ShapeGizmosGroup>,
    tile_selections: Res<TileSelections>,
) {
    if tile_selections.tool != ToolSelection::TilePaint {
        return;
    }

    let (tilemap_entity, tilemap_collision) = shape_tilemap.into_inner();
    let (camera_entity, camera) = shape_camera.into_inner();
    for (&ray_id, &ray) in ray_map.iter() {
        if ray_id.camera != camera_entity {
            continue;
        }

        let hit = tilemap_collision.ray_intersection(ray)
            .map(|hit| {

                let (plane, position) = hit.face.to_primitive(hit.tile);
                let isometry = Transform::from_translation(position).looking_to(plane.normal, Dir3::Y);
                gizmos.rect(isometry.to_isometry(), plane.half_size * 2.0, Color::WHITE);

                (
                    tilemap_entity,
                    HitData {
                        camera: ray_id.camera,
                        depth: hit.time_of_impact,
                        position: Some(ray.get_point(hit.time_of_impact)),
                        normal: Some(hit.hit_normal),
                        extra: TileHitData {
                            tile: hit.tile,
                            face: hit.face,
                        }.into(),
                    }
                )
            });

        output_messages.write(PointerHits {
            pointer: ray_id.pointer,
            picks: hit.as_slice().into(),
            order: camera.order as f32,
        });
    }
}
