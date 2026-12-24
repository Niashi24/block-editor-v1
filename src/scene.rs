use std::{
    collections::VecDeque, fs::File, io::{self, BufWriter, ErrorKind}, path::{Path, PathBuf}, sync::{Arc, Mutex},
};

use bevy::{
    app::{Plugin, PostStartup, PostUpdate, Update}, asset::{Asset, AssetApp, AssetEvent, AssetEventSystems, AssetLoadError, AssetLoader, AssetMut, AssetServer, Assets, Handle, io::AssetReaderError, uuid_handle}, camera::visibility::Visibility, color::Color, ecs::{lifecycle::HookContext, prelude::*, world::DeferredWorld}, feathers::controls::ButtonVariant, image::{Image, TRANSPARENT_IMAGE_HANDLE}, input::{ButtonInput, keyboard::KeyCode}, log::info, math::{Isometry3d, Quat}, pbr::{MeshMaterial3d, StandardMaterial}, reflect::{Reflect, TypePath}, scene::{EntityCommandsSceneExt, Scene, SceneComponent, bsn, on}, tasks::AsyncComputeTaskPool, transform::components::Transform, ui::widget::{ImageNode, Text}, utils::default,
};
use relative_path::{RelativePath, RelativePathBuf};
use ron::{extensions::Extensions, ser::PrettyConfig};
use serde::{Deserialize, Serialize};
// use snafu::{ResultExt, Whatever, whatever};
use tiny_bail::{or_return, or_return_quiet};

use crate::{AtlasView, CurrentFileLabel, MainTilemap, TileSelections, ToolButton, ToolState, VIEWPORT_RENDER_LAYER, file::{FileDialogSettings, FileLoaded, FileSaved, LoadFile, SaveFile}, observe_draw_hit_gizmos, on_drag_tilemap, on_press_grid_tilemap, on_release_finalize, tilemap::{TilemapAsset, TilemapCollision, TilesetAsset}};
use crate::{
    TilemapCamera,
    tilemap::{self, Tilemap, SerializableTilemapData},
};

pub struct ScenePlugin;

impl Plugin for ScenePlugin {
    fn build(&self, app: &mut bevy::app::App) {
        let save_data = match std::fs::read_to_string("editor.toml") {
            Ok(file) => toml::from_str::<EditorSaveData>(&file).unwrap(),
            Err(err) if err.kind() == ErrorKind::NotFound => {
                let save_data = EditorSaveData::default();

                let file = toml::to_string_pretty(&save_data).unwrap();
                std::fs::write("editor.toml", &file).unwrap();

                save_data
            }
            Err(err) => panic!("error reading save data: {err}"),
        };

        let mut image_assets = app.world_mut().resource_mut::<Assets<StandardMaterial>>();

        image_assets
            .insert(&DEFAULT_TILEMAP_MATERIAL, StandardMaterial {
                base_color: Color::srgb_u32(0x393533),
                ..default()
            })
            .unwrap();

        app.insert_resource(EditorData {
            save_data,
        })
        .init_asset::<SceneAsset>()
        .init_resource::<SceneLoadState>()
        .register_asset_loader(SceneAssetLoader)
        .add_systems(PostStartup, Self::load_latest_scene)
        .add_systems(Update, (Self::load_keybind, Self::save_keybind))
        .add_systems(PostUpdate, EditorScene::update_load_state.after(AssetEventSystems))
        .add_observer(make_new_scene);

        let mut image_assets = app.world_mut().resource_mut::<Assets<SceneAsset>>();

        image_assets
            .insert(&Handle::default(), SceneAsset::default()).unwrap();

    }
}

pub const DEFAULT_TILEMAP_MATERIAL: Handle<StandardMaterial> = uuid_handle!("37ba1620-59c7-424e-8df3-5d8849dbd472");

#[derive(Debug, Clone, Copy, Event)]
pub struct NewScene;


#[derive(Debug, Clone, Default, Eq, PartialEq, Hash, Resource)]
pub enum SceneLoadState {
    #[default]
    Normal,
    LoadingScene(Handle<SceneAsset>),
    LoadingTileset(Handle<TilesetAsset>),
    LoadingTilesetImage(Handle<Image>),
}

impl SceneLoadState {
    pub fn is_loading(&self) -> bool {
        match self {
            SceneLoadState::Normal => false,
            SceneLoadState::LoadingScene(_) | SceneLoadState::LoadingTileset(_) | SceneLoadState::LoadingTilesetImage(_) => true,
        }
    }
}

fn make_new_scene(
    _: On<NewScene>,
    mut scenes: ResMut<Assets<SceneAsset>>,
    mut tilemaps: ResMut<Assets<TilemapAsset>>,
    mut editor_scene: Single<&mut EditorScene>,
    mut commands: Commands,
) {
    let new_scene = scenes.add(SceneAsset {
        tilemap: tilemaps.add(TilemapAsset::default()),
        ..default()
    });

    editor_scene.0 = new_scene;

    commands.queue(EditorScene::regenerate_scene());
}

impl ScenePlugin {
    pub const LOAD_SAVE_SCENE_SETTINGS: FileDialogSettings = FileDialogSettings {
        name: "BE Scene (.bes)",
        extensions: &["bes"],
    };

    fn load_latest_scene(
        editor_data: Res<EditorData>,
        asset_server: Res<AssetServer>,
        mut load_state: ResMut<SceneLoadState>,
    ) {
        let path = or_return!(editor_data.save_data.recent_scenes.front()).clone();

        *load_state = SceneLoadState::LoadingScene(asset_server.load(path));
    }

    pub fn on_new_load_file(
        e: On<FileLoaded>,
        asset_server: Res<AssetServer>,
        mut load_state: ResMut<SceneLoadState>,
    ) {
        *load_state = SceneLoadState::LoadingScene(asset_server.load(e.1.clone()));
    }

    fn load_keybind(
        mut commands: Commands,
        scene_entity: Single<Entity, With<EditorScene>>,
        input: Res<ButtonInput<KeyCode>>,
    ) {
        if input.pressed(KeyCode::ControlLeft) && input.just_pressed(KeyCode::KeyO) {
            commands.entity(*scene_entity)
                .trigger(LoadFile::new(Self::LOAD_SAVE_SCENE_SETTINGS));
        }
    }

    // pub fn load(
    //     commands: &mut Commands,
    //     editor_data: &mut EditorData,
    //     mut tilemap: &mut Tilemap,
    //     tilemap_entity: Entity,
    //     mut camera_entity: Single<&mut Transform, With<TilemapCamera>>,
    //     asset_server: Res<AssetServer>,
    //     mut history: ResMut<History>,
    //     mut view_image: Single<&mut ImageNode, With<AtlasView>>,
    //     mut tile_selections: ResMut<TileSelections>,
    // ) {
    //     let path = or_return!(editor_data.current_scene_path.as_ref());

    //     let SceneSerializable {
    //         camera,
    //         history: saved_history,
    //         tilemap,
    //     } = or_return!(SceneSerializable::load(path));

    //     // tilemap_data.image = Some(TilemapImage {
    //     //     path: String::from("atlas.png"),
    //     //     image_width: 160,
    //     //     image_height: 110,
    //     //     tile_width: 16,
    //     //     tile_height: 11,
    //     // });

    //     *tilemap = Tilemap::default();

    //     Self::set_tilemap_image(
    //         tilemap.image,
    //         &mut tilemap,
    //         tilemap_entity,
    //         &mut view_image,
    //         &asset_server,
    //         commands,
    //         path.as_path(),
    //         &mut tile_selections,
    //     );

    //     for (tile, tile_data) in tilemap.tiles.into_iter() {
    //         tilemap.insert(tile, tile_data);
    //     }

    //     *history = saved_history;
    //     **camera_entity = Transform::from_isometry(camera);
    // }

    // pub fn set_tilemap_image(
    //     image: Option<TilemapImage>,
    //     tilemap: &mut Tilemap,
    //     tilemap_entity: Entity,
    //     view_image: &mut ImageNode,
    //     asset_server: &AssetServer,
    //     commands: &mut Commands,
    //     current_scene_path: &Path,
    //     tile_selections: &mut TileSelections,
    // ) {
    //     // let Some(image) = image else {
    //     //     tilemap.data.image = None;
    //     //     view_image.image = TRANSPARENT_IMAGE_HANDLE;
    //     //     commands.entity(tilemap_entity)
    //     //         .insert(MeshMaterial3d(DEFAULT_TILEMAP_MATERIAL));
    //     //     return;
    //     // };

    //     let (image_handle, mat) = match image.as_ref() {
    //         None => {
    //             (TRANSPARENT_IMAGE_HANDLE, DEFAULT_TILEMAP_MATERIAL)
    //         }
    //         Some(image) => {
    //             let img_path = image.path.to_path(current_scene_path.parent().unwrap());
    //             let img = asset_server.load(img_path);

    //             let mat = asset_server.add(StandardMaterial::from(img.clone()));
    //             (img, mat)
    //         }
    //     };

    //     commands.entity(tilemap_entity)
    //         .insert(MeshMaterial3d(mat));
    //     view_image.image = image_handle;
    //     tilemap.data.tileset = image;

    //     tile_selections.cube = [0; 6];
    //     tile_selections.tile = 0;
    // }

    pub fn on_new_save_file(
        e: On<FileSaved>,
        mut editor_data: ResMut<EditorData>,
        mut scene: Single<&mut EditorScene>,
        asset_server: Res<AssetServer>,
        mut scenes: ResMut<Assets<SceneAsset>>,
        tilemaps: Res<Assets<TilemapAsset>>,
        camera_entity: Single<&Transform, With<TilemapCamera>>,
        history: Res<History>,
        tile_selections: Res<TileSelections>,
        mut text: Single<&mut Text, With<CurrentFileLabel>>,
        mut tilemap: Single<&mut Tilemap, With<MainTilemap>>
    ) -> Result<(), BevyError> {
        let FileSaved(_, path) = &*e;

        {
            let mut scene_asset = scenes.get_mut(&scene.0).context("get scene value")?;

            editor_data.set_scene_path(path.clone(), &mut text);

            Self::update_and_save(
                &mut scene_asset,
                path.as_path(),
                &tilemaps,
                &camera_entity,
                &history,
                &tile_selections,
            )?;
        }

        if scene.0.path().is_none_or(|p| p.path() != path) {
            let scene_asset = scenes.remove(&scene.0).context("extract old scene value")?;

            scene.0 = asset_server.add_with_path(path.clone(), scene_asset);
            // tilemap.0 = scene.0.clone();
        }

        Ok(())
    }

    fn save_keybind(
        editor_scene: Single<(Entity, &EditorScene)>,
        mut scenes: ResMut<Assets<SceneAsset>>,
        camera_entity: Single<&Transform, With<TilemapCamera>>,
        tilemaps: Res<Assets<TilemapAsset>>,
        input: Res<ButtonInput<KeyCode>>,
        history: Res<History>,
        tile_selections: Res<TileSelections>,
        tilemap: Single<&Tilemap, With<MainTilemap>>,
        mut commands: Commands,
    ) -> Result<(), BevyError> {

        let (scene_entity, editor_scene) = editor_scene.into_inner();


        if input.pressed(KeyCode::ControlLeft) && input.just_pressed(KeyCode::KeyS) {
            if let Some(path) = editor_scene.0.path() && !input.pressed(KeyCode::ShiftLeft) {
                let mut scene = scenes.get_mut(&editor_scene.0).context("backing value for scene")?;

                Self::update_and_save(
                    &mut scene,
                    path.path(),
                    &tilemaps,
                    &camera_entity,
                    &history,
                    &tile_selections,
                )?;
            } else {
                commands.entity(scene_entity)
                    .trigger(SaveFile::new(Self::LOAD_SAVE_SCENE_SETTINGS));
            }
        }

        Ok(())
    }


    pub fn update_and_save(
        scene: &mut SceneAsset,
        path: &Path,
        tilemaps: &Assets<TilemapAsset>,
        camera_transform: &Transform,
        history: &History,
        tile_selections: &TileSelections,
    ) -> Result<(), BevyError> {

        scene.camera = camera_transform.to_isometry();
        scene.history = history.clone();
        scene.selections = tile_selections.clone();

        let saved_scene = SceneSerializable::from_scene(
            &scene,
            path,
            tilemaps,
        ).unwrap();

        // dbg!(&saved_scene.tilemap);

        saved_scene.save(path)?;
        if let Some(tilemap_path) = scene.tilemap.path() && tilemap_path.path() != path {
            let tilemap = tilemaps.get(&scene.tilemap)
                .context("couldn't save tilemap: no value behind tilemap handle")?;

            let tileset = tilemap.tileset.path()
                .map(|p| p.path().relative_to(tilemap_path.path().parent().unwrap()).unwrap());

            let data = SerializableTilemapData {
                tiles: tilemap.tiles.clone(),
                tileset,
            };

            data.save(tilemap_path.path())?;
        }

        Ok(())
    }
}

enum SelectionState {
    Waiting,
    Ready(Option<PathBuf>),
}

#[derive(Clone, Debug, Resource)]
pub struct EditorData {
    save_data: EditorSaveData,
}

impl EditorData {
    pub fn set_scene_path(&mut self, path: PathBuf, text: &mut Text) {
        text.0 = path.file_prefix().unwrap().to_string_lossy().to_string();

        self.save_data.recent_scenes.retain(|x| x != &path);
        self.save_data.recent_scenes.push_front(path);
        self.save_data.save();
    }

    pub fn remove_path(&mut self, path: &Path) {
        self.save_data.recent_scenes.retain(|x| x != path);
        self.save_data.save();
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
pub struct EditorSaveData {
    pub recent_scenes: VecDeque<PathBuf>,
}
impl EditorSaveData {
    fn save(&self) {
        let file = toml::to_string_pretty(&self).unwrap();
        std::fs::write("editor.toml", &file).unwrap();
    }
}

#[derive(Clone, Debug, SceneComponent, FromTemplate, Reflect)]
#[component(on_insert)]
pub struct EditorScene(pub Handle<SceneAsset>);

impl EditorScene {

    fn scene() -> impl Scene {
        bsn! {
            Name("Scene")
            Transform
            Visibility
            on(ScenePlugin::on_new_load_file)
            on(ScenePlugin::on_new_save_file)
            Children [
                Name("Main Tilemap")
                MainTilemap
                VIEWPORT_RENDER_LAYER
                Tilemap
                TilemapCollision

                on(observe_draw_hit_gizmos)
                on(on_press_grid_tilemap)
                on(on_drag_tilemap)
                on(on_release_finalize)
            ]
        }
    }

    fn on_insert(mut world: DeferredWorld, _context: HookContext) {
        // world.commands().run_system_cached(|
        //     scene: Single<&EditorScene>,
        //     mut editor_tilemap: Single<&mut Tilemap, With<MainTilemap>>,
        //     mut camera: Single<&mut Transform, With<TilemapCamera>>,
        //     mut history: ResMut<History>,
        //     scenes: Res<Assets<SceneAsset>>,
        //     | {
        //     let scene = or_return_quiet!(scenes.get(&scene.0));

        //     Self::regenerate_scene(
        //         scene,
        //         &mut editor_tilemap,
        //         &mut camera,
        //         &mut history,
        //     )
        // });
    }

    fn update_load_state(
        mut scene: Single<&mut EditorScene>,
        mut load_state: ResMut<SceneLoadState>,
        asset_server: Res<AssetServer>,
        mut commands: Commands,
        mut editor_data: ResMut<EditorData>,
        main_tilemap: Single<&Tilemap, With<MainTilemap>>,
        mut tilemaps: ResMut<Assets<TilemapAsset>>,
        mut tilesets: ResMut<Assets<TilesetAsset>>,
    ) {

        use bevy::asset::RecursiveDependencyLoadState as RDLS;

        match &*load_state {
            SceneLoadState::Normal => {},
            SceneLoadState::LoadingScene(scene_handle) => {
                match asset_server.recursive_dependency_load_state(scene_handle) {
                    RDLS::NotLoaded | RDLS::Loading => {},
                    RDLS::Loaded => {
                        let scene_handle = scene_handle.clone();
                        info!("Finished loading scene `{}`", scene_handle.path().unwrap());
                        scene.0 = scene_handle;


                        commands.queue(EditorScene::regenerate_scene());

                        *load_state = SceneLoadState::Normal;
                    },
                    RDLS::Failed(asset_load_error) => {
                        match &*asset_load_error {
                            AssetLoadError::AssetReaderError(AssetReaderError::NotFound(path)) => {
                                editor_data.remove_path(path);
                            }
                            _ => {}
                        }

                        *load_state = SceneLoadState::Normal;
                    },
                }
            },
            SceneLoadState::LoadingTileset(tileset_handle) => {

                match asset_server.recursive_dependency_load_state(tileset_handle) {
                    RDLS::NotLoaded | RDLS::Loading => {},
                    RDLS::Loaded => {
                        let tileset_handle = tileset_handle.clone();
                        info!("Finished loading tileset `{}`", tileset_handle.path().unwrap());

                        let mut tilemap = tilemaps.get_mut(&main_tilemap.0).unwrap();
                        tilemap.tileset = tileset_handle;

                        *load_state = SceneLoadState::Normal;
                    },
                    RDLS::Failed(_) => {
                        *load_state = SceneLoadState::Normal;
                    },
                }
            },
            SceneLoadState::LoadingTilesetImage(image_handle) => {
                match asset_server.recursive_dependency_load_state(image_handle) {
                    RDLS::NotLoaded | RDLS::Loading => {},
                    RDLS::Loaded => {
                        let image_handle = image_handle.clone();
                        info!("Finished loading image `{}`", image_handle.path().unwrap());

                        let tilemap = tilemaps.get(&main_tilemap.0).unwrap();
                        let mut tileset = tilesets.get_mut(&tilemap.tileset).unwrap();
                        tileset.image = image_handle;

                        *load_state = SceneLoadState::Normal;
                    },
                    RDLS::Failed(_) => {
                        *load_state = SceneLoadState::Normal;
                    },
                }
            },
        }
    }

    pub fn regenerate_scene() -> impl Command {
        fn apply_scene(
            scene: &SceneAsset,
            editor_tilemap: &mut Tilemap,
            camera_transform: &mut Transform,
            history: &mut History,
            tile_selections: &mut TileSelections,
            tool_state: &mut ToolState,
            tool_variants: &mut Query<(&mut ButtonVariant, &ToolButton)>,
        ) {
            let SceneAsset { camera, history: scene_history, selections, tilemap } = scene;
            editor_tilemap.0 = tilemap.clone();
            *camera_transform = Transform::from_isometry(*camera);
            *history = scene_history.clone();
            *tile_selections = selections.clone();
        }


        |w: &mut World| {
            w.run_system_cached(|
                scene: Single<&EditorScene>,
                mut editor_tilemap: Single<&mut Tilemap, With<MainTilemap>>,
                mut camera: Single<&mut Transform, With<TilemapCamera>>,
                mut history: ResMut<History>,
                mut tile_selections: ResMut<TileSelections>,
                scenes: Res<Assets<SceneAsset>>,
                mut tool_state: Single<&mut ToolState>,
                mut tool_variants: Query<(&mut ButtonVariant, &ToolButton)>
                | {

                info!("regenerating scene...");

                let scene = or_return!(scenes.get(&scene.0));

                apply_scene(
                    scene,
                    &mut editor_tilemap,
                    &mut camera,
                    &mut history,
                    &mut tile_selections,
                    &mut tool_state,
                    &mut tool_variants,
                )
            })
            .unwrap();
        }
    }
}

#[derive(Clone, Debug, Asset, TypePath)]
pub struct SceneAsset {
    pub camera: Isometry3d,
    pub history: History,
    pub selections: TileSelections,
    pub tilemap: Handle<TilemapAsset>,
}

impl Default for SceneAsset {
    fn default() -> Self {
        SceneAsset {
            camera: Transform::from_xyz(0.0, 15.0, 15.0)
                .with_rotation(Quat::from_rotation_x(-45.0f32.to_radians()))
                .to_isometry(),
            history: Default::default(),
            selections: TileSelections::default(),
            tilemap: Default::default(),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct SceneSerializable {
    pub camera: Isometry3d,
    pub history: History,
    pub selections: TileSelections,
    pub tilemap: SceneTilemapRef,
}

impl SceneSerializable {
    pub fn from_scene(
        scene: &SceneAsset,
        path: &Path,
        tilemaps: &Assets<TilemapAsset>,
    ) -> Result<Self, &'static str> {

        let tilemap = match scene.tilemap.path() {
            Some(tile_path) if tile_path.path() != path => {
                let rel_path = tile_path.path().relative_to(path.parent().unwrap()).unwrap();
                SceneTilemapRef::Reference(rel_path)
            }
            _ => {
                let Some(tilemap) = tilemaps.get(&scene.tilemap) else {
                    return Err("couldn't retrieve tilemap from handle");
                };

                let rel_tileset_path = tilemap.tileset.path()
                    .map(|tileset_path| {
                        tileset_path.path().relative_to(path.parent().unwrap()).unwrap()
                    });

                SceneTilemapRef::Embedded(SerializableTilemapData {
                    tiles: tilemap.tiles.clone(),
                    tileset: rel_tileset_path,
                })
            }
        };

        Ok(SceneSerializable {
            camera: scene.camera,
            history: scene.history.clone(),
            selections: scene.selections.clone(),
            tilemap,
        })
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum SceneTilemapRef {
    Embedded(SerializableTilemapData),
    Reference(RelativePathBuf),
}

#[derive(TypePath)]
struct SceneAssetLoader;

impl AssetLoader for SceneAssetLoader {
    type Asset = SceneAsset;

    type Settings = ();

    type Error = BevyError;

    async fn load(
        &self,
        reader: &mut dyn bevy::asset::io::Reader,
        _: &Self::Settings,
        load_context: &mut bevy::asset::LoadContext<'_>,
    ) -> Result<Self::Asset, Self::Error> {
        let mut buffer = Vec::new();
        reader.read_to_end(&mut buffer).await?;

        let deserialized: SceneSerializable = ron::de::from_bytes(&buffer)?;

        let tilemap: Handle<TilemapAsset> = match deserialized.tilemap {
            SceneTilemapRef::Embedded(serializable_tilemap_data) => {
                let tileset = serializable_tilemap_data.tileset
                    .map(|ts| ts.to_logical_path(load_context.path().path().parent().unwrap()))
                    .map(|ts| load_context.load::<TilesetAsset>(ts))
                    .unwrap_or_default();

                let tilemap = TilemapAsset {
                    tiles: serializable_tilemap_data.tiles,
                    tileset,
                };

                load_context.add_labeled_asset("Tilemap", tilemap)
            },
            SceneTilemapRef::Reference(path) => {
                let path = path.to_logical_path(load_context.path().path().parent().unwrap());

                load_context.load(path)
            },
        };

        Ok(SceneAsset {
            camera: deserialized.camera,
            history: deserialized.history,
            selections: deserialized.selections,
            tilemap,
        })
    }

    fn extensions(&self) -> &[&str] {
        &["bes"]
    }
}

#[derive(Default, Debug, Serialize, Deserialize, Resource)]
pub struct History {
    history: Vec<Box<dyn TilemapUndo>>,
    redo: Vec<Box<dyn TilemapRedo>>,
}

impl Clone for History {
    fn clone(&self) -> Self {
        let history = self.history.iter().map(|x| x.clone_dyn()).collect();

        let redo = self.redo.iter().map(|x| x.clone_dyn()).collect();

        Self { history, redo }
    }
}

impl History {
    pub fn queue(&mut self, action: Box<dyn TilemapUndo>) {
        self.history.push(action);
        self.redo.clear();
    }

    pub fn undo() -> impl EntityCommand {
        move |mut tilemap_entity: EntityWorldMut<'_>| {
            let to_undo = or_return!(tilemap_entity.resource_mut::<History>().history.pop());

            let result = tilemap_entity.resource_scope::<Assets<TilemapAsset>, Result<_, _>>(|world, mut tilemaps| {
                let tilemap = world.get::<Tilemap>().unwrap();
                let tilemap = tilemaps.get_mut(&tilemap.0);

                match tilemap {
                    None => Err(to_undo),
                    Some(tilemap) => {
                        Ok(world.reborrow_scope(|w| to_undo.undo(tilemap, w)))
                    }
                }
            });

            match result {
                Err(to_undo) => tilemap_entity.resource_mut::<History>().history.push(to_undo),
                Ok(redo) => tilemap_entity.resource_mut::<History>().redo.push(redo),
            };
        }
    }

    pub fn redo() -> impl EntityCommand {
        move |mut tilemap_entity: EntityWorldMut<'_>| {
            let to_redo = or_return!(tilemap_entity.resource_mut::<History>().redo.pop());

            let result = tilemap_entity.resource_scope::<Assets<TilemapAsset>, Result<_, _>>(|world, mut tilemaps| {
                let tilemap = world.get::<Tilemap>().unwrap();
                let tilemap = tilemaps.get_mut(&tilemap.0);

                match tilemap {
                    None => Err(to_redo),
                    Some(tilemap) => Ok(world.reborrow_scope(|w| to_redo.redo(tilemap, w))),
                }
            });

            match result {
                Err(to_redo) => tilemap_entity.resource_mut::<History>().redo.push(to_redo),
                Ok(undo) => tilemap_entity.resource_mut::<History>().history.push(undo),
            };
        }
    }
}

#[typetag::serde]
pub trait TilemapRedo: core::fmt::Debug + Send + Sync + 'static {
    fn redo(self: Box<Self>, tilemap: AssetMut<'_, TilemapAsset>, tilemap_world: EntityWorldMut) -> Box<dyn TilemapUndo>;
    fn clone_dyn(&self) -> Box<dyn TilemapRedo>;
}

#[typetag::serde]
pub trait TilemapUndo: core::fmt::Debug + Send + Sync + 'static {
    fn undo(self: Box<Self>, tilemap: AssetMut<'_, TilemapAsset>, tilemap_world: EntityWorldMut) -> Box<dyn TilemapRedo>;
    fn clone_dyn(&self) -> Box<dyn TilemapUndo>;
}

impl Default for SceneSerializable {
    fn default() -> Self {
        Self {
            tilemap: SceneTilemapRef::Embedded(SerializableTilemapData::default()),
            selections: TileSelections::default(),
            camera: Default::default(),
            history: History::default(),
        }
    }
}

impl SceneSerializable {
    pub fn save(&self, path: &Path) -> Result<(), BevyError> {
        let file = File::create(path).context("create file")?;
        let mut file = BufWriter::new(file);
        ron::Options::default()
            .to_io_writer_pretty(&mut file, &self, PrettyConfig::new())?;

        println!("Successfully saved scene.");

        Ok(())
    }

    pub fn load(path: &Path) -> Result<Self, BevyError> {
        let file = std::fs::File::open(path)?;

        let scene = ron::Options::default()
            .with_default_extension(Extensions::IMPLICIT_SOME)
            .from_reader::<_, SceneSerializable>(file)?;

        Ok(scene)
    }
}

pub trait PathExt {
    type Error;

    fn relative_to(&self, root: impl AsRef<Path>) -> Result<RelativePathBuf, Self::Error>;
}

impl<T: AsRef<Path>> PathExt for T {
    type Error = std::io::Error;

    /// Constructs a [RelativePathBuf] of this path relative to the given root path. Think of it as the inverse of [RelativePath::to_path]. It is required that the paths are **canonicalizable** ([Path::canonicalize] returns `Ok(_)`).
    fn relative_to(&self, root: impl AsRef<Path>) -> io::Result<RelativePathBuf> {
        fn get_relative_path(mut root: &Path, file: &Path) -> io::Result<RelativePathBuf> {
            let mut root = root.canonicalize()?;

            if !root.is_dir() {
                root.pop();
            }

            let file = file.canonicalize()?;

            // dbg!(&root, &file);

            let mut root_comps = root.components();
            let mut file_comps = file.components();

            // let mut zipped = (&mut root_comps).zip(&mut file_comps);

            let (_a, b) = loop {
                let a = root_comps.next();
                let Some(a) = a else {
                    // root parent of file"
                    return Ok(RelativePath::new(&file_comps.as_path().to_string_lossy()).to_owned());
                };
                let b = file_comps.next();
                let Some(b) = b else {
                    // "file parent of root"
                    let mut out = RelativePathBuf::new();
                    out.push("..");
                    for _ in root_comps {
                        out.push("..");
                    }
                    return Ok(out);
                };

                if a != b {
                    // dbg!(a, b);
                    break (a, b);
                }
            };

            // at least one directory down, then up

            let mut out = RelativePathBuf::new();

            out.push("..");

            for _ in root_comps {
                out.push("..");
            }

            out.push(&*b.as_os_str().to_string_lossy());

            out.push(RelativePath::new(&file_comps.as_path().to_string_lossy()));

            Ok(out)
        }

        let file = self.as_ref();
        let root = root.as_ref();
        get_relative_path(root, file)
    }
}



#[cfg(test)]
mod test {
    use std::assert_matches;

use relative_path::RelativePath;

    use crate::scene::PathExt;

    #[test]
    fn test_get_relative_path() {
        assert_matches!(
            "Cargo.lock".relative_to("."),
            Ok(p) if &p == RelativePath::new("Cargo.lock")
        );

        assert_matches!(
            "Cargo.lock".relative_to("Cargo.toml"),
            Ok(p) if &p == RelativePath::new("Cargo.lock")
        );

        assert_matches!(
            ".".relative_to("src/main.rs"),
            Ok(p) if &p == RelativePath::new("..")
        );

        assert_matches!(
            "Cargo.lock".relative_to("src/main.rs"),
            Ok(p) if &p == RelativePath::new("../Cargo.lock")
        );
    }
}
