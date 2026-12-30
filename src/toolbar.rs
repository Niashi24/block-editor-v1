
use std::{assert_matches, sync::Arc};

use bevy::{
    asset::AssetMut, camera::{ImageRenderTarget, RenderTarget, ScalingMode, visibility::RenderLayers}, color::palettes::{css::{BLUE, GREEN, RED}, tailwind::{GRAY_400, GRAY_500, GRAY_700, GREEN_500, RED_800}}, dev_tools::infinite_grid::{InfiniteGrid, InfiniteGridPlugin, InfiniteGridSettings}, ecs::{schedule::{LogLevel, ScheduleBuildSettings}, template::{EntityTemplate, TemplateContext}}, feathers::{
        FeathersPlugins,
        controls::{ButtonVariant, FeathersButton, FeathersSlider},
        dark_theme::create_dark_theme,
        display::caption,
        theme::UiTheme,
    }, image::TRANSPARENT_IMAGE_HANDLE, input::mouse::{AccumulatedMouseMotion, AccumulatedMouseScroll}, math::NormedVectorSpace, picking::{PickingSystems, backend::{
        HitData, HitDataExtra, PointerHits,
        ray::{RayId, RayMap},
    }}, platform::collections::{HashMap, HashSet, hash_map::Entry}, prelude::*, render::render_resource::TextureFormat, ui::debug::print_ui_layout_tree, ui_widgets::{Activate, SliderValue, ValueChange}, window::CursorIcon,
};
use serde::{Deserialize, Serialize};
use tiny_bail::{or_continue_quiet, or_return, or_return_quiet};

use crate::{
    MainTilemap, SHAPE_RENDER_LAYER, ShapeGizmosGroup, ShapeSelection, TileFace::{self, InfinitePlane}, TileHitData, TileSelections, TilemapCamera, ToolSelection, file::{FileDialogPlugin, FileLoaded, FileSaved, LoadFile, SaveFile}, scene::{EditorScene, History, NewScene, SceneAsset, SceneLoadState, ScenePlugin}, tilemap::{Dir, TileData, TileType, Tilemap, TilemapAsset, TilemapCollision, TilemapPlugin, TilesetAsset, tilemap_coord_to_center}, undo::{AddingDiff, RemovingDiff},
};

pub struct ToolbarPlugin;

impl Plugin for ToolbarPlugin {
    fn build(&self, app: &mut App) {
        app
            .add_systems(
            Update,
            (
                ToolButtons::keyboard_tool,
                update_current_tile_view,
                update_shape_tilemap,
                update_atlas_view,
                sync_shape_tileset,
            )
        )
            .add_systems(PreUpdate, shape_tilemap_hits.in_set(PickingSystems::Backend));
    }
}

#[derive(Component, Clone, Copy, Debug, Default, Reflect)]
pub struct ShapeTilemap;

#[derive(Component, Clone, Copy, Debug, Default, Reflect)]
pub struct ShapeTilemapPivot;

#[derive(Component, Default, Debug, Clone, Copy, Reflect)]
pub struct ShapeCamera;

pub fn camera_shape_editor() -> impl Scene {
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

pub fn shape_editor_scn() -> impl Scene {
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

pub fn save_button_activate(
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
                        .trigger(SaveFile::new(crate::file::FileDialogSettings {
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
                        .trigger(LoadFile::new(crate::file::FileDialogSettings {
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
                        .trigger(LoadFile::new(crate::file::FileDialogSettings {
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

pub fn toolbar(shape_camera_entity: EntityTemplate) -> impl Scene {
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
