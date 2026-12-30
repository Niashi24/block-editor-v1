use crate::tilemap::TileData;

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
    tilemap::TilemapAsset,
};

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

pub struct UndoPlugin;

impl Plugin for UndoPlugin {
    fn build(&self, app: &mut App) {
        // app.add_systems(
        //     Update,
        //     (
        //     ).chain()
        // );
    }
}

#[derive(Debug, Clone, Reflect, Serialize, Deserialize)]
pub struct PaintingDiff {
    pub face: u32,
    pub inserted: HashMap<(IVec3, u8), u32>,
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
    pub tile: TileData,
    pub added: HashSet<IVec3>,
    pub inserted: HashMap<IVec3, TileData>,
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
pub struct RemovingDiff(pub HashMap<IVec3, TileData>);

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
