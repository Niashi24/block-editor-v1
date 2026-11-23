use std::{path::PathBuf, sync::Mutex};

use bevy::{prelude::*, tasks::AsyncComputeTaskPool};


pub struct FileDialogPlugin;

impl Plugin for FileDialogPlugin {
    fn build(&self, app: &mut bevy::app::App) {
        app
            .add_observer(load_file_observer)
            .add_observer(save_file_observer)
            .init_resource::<FileDialogState>()
            .add_systems(PreUpdate, manage_dialog);
    }
}

#[derive(EntityEvent, Clone, Copy, Debug)]
pub struct LoadFile {
    #[event_target]
    entity: Entity,
    settings: FileDialogSettings,
}

impl LoadFile {
    pub fn new(settings: FileDialogSettings) -> impl FnOnce(Entity) -> Self {
        move |e| Self { entity: e, settings }
    }
}

#[derive(EntityEvent, Clone, Debug)]
pub struct FileLoaded(#[event_target] pub Entity, pub PathBuf);

#[derive(EntityEvent, Clone, Copy, Debug)]
pub struct SaveFile {
    #[event_target]
    entity: Entity,
    settings: FileDialogSettings,
}

impl SaveFile {
    pub fn new(settings: FileDialogSettings) -> impl FnOnce(Entity) -> Self {
        move |e| Self { entity: e, settings }
    }
}

#[derive(EntityEvent, Clone, Debug)]
pub struct FileSaved(#[event_target] pub Entity, pub PathBuf);

#[derive(Clone, Debug)]
enum SelectionState {
    Waiting,
    Ready(Option<PathBuf>),
}

static FILE_RESULT: Mutex<Option<SelectionState>> = Mutex::new(None);

#[derive(Debug, Clone, Copy)]
pub struct FileDialogSettings {
    pub name: &'static str,
    pub extensions: &'static [&'static str],
}

fn load_file_observer(
    load_file: On<LoadFile>,
    mut dialog_state: ResMut<FileDialogState>,
) {
    if !matches!(&*dialog_state, FileDialogState::Idle) {
        return;
    }

    *dialog_state = FileDialogState::Loading(load_file.entity);

    *FILE_RESULT.lock().unwrap() = Some(SelectionState::Waiting);

    let settings = load_file.settings;

    AsyncComputeTaskPool::get()
        .spawn(async move {
            let file = rfd::AsyncFileDialog::new()
                .add_filter(settings.name, settings.extensions)
                .set_directory("assets")
                .pick_file()
                .await;

            *FILE_RESULT.lock().unwrap() =
                Some(SelectionState::Ready(file.map(|handle| handle.path().to_path_buf())));
        })
        .detach();
}

fn save_file_observer(
    load_file: On<SaveFile>,
    mut dialog_state: ResMut<FileDialogState>,
) {
    if !matches!(&*dialog_state, FileDialogState::Idle) {
        return;
    }

    *dialog_state = FileDialogState::Saving(load_file.entity);
    *FILE_RESULT.lock().unwrap() = Some(SelectionState::Waiting);

    let settings = load_file.settings;

    AsyncComputeTaskPool::get()
        .spawn(async move {
            let file = rfd::AsyncFileDialog::new()
                .add_filter(settings.name, settings.extensions)
                .set_directory("assets")
                .save_file()
                .await;

            *FILE_RESULT.lock().unwrap() =
                Some(SelectionState::Ready(file.map(|handle| handle.path().to_path_buf())));
        })
        .detach();
}

fn manage_dialog(
    mut dialog_state: ResMut<FileDialogState>,
    mut commands: Commands,
) {
    match &*dialog_state {
        FileDialogState::Idle => {},
        FileDialogState::Loading(entity) => {
            let mut result = FILE_RESULT.lock().unwrap();
            if let Some(SelectionState::Ready(file)) = &*result {
                if let Some(file) = file {
                    commands.entity(*entity)
                        .trigger(|e| FileLoaded(e, file.clone()));
                }
                *result = None;
                *dialog_state = FileDialogState::Idle;
            }
        },
        FileDialogState::Saving(entity) => {
            let mut result = FILE_RESULT.lock().unwrap();
            if let Some(SelectionState::Ready(file)) = &*result {
                if let Some(file) = file {
                    commands.entity(*entity)
                        .trigger(|e| FileSaved(e, file.clone()));
                }
                *result = None;
                *dialog_state = FileDialogState::Idle;
            }
        },
    }
}

#[derive(Resource, Debug, Clone, Copy, Default)]
enum FileDialogState {
    #[default]
    Idle,
    Loading(Entity),
    Saving(Entity),
}
