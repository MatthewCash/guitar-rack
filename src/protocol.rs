use serde::{Deserialize, Serialize};

use crate::state::{CatalogPlugin, RackState};

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum MidiTarget {
    Master,
    Parameter { id: String, symbol: String },
    Bypass { id: String },
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum MidiMode {
    #[default]
    Absolute,
    Relative,
    RelativeFromAbsolute,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct MidiBinding {
    pub channel: u8,
    pub cc: u8,
    pub target: MidiTarget,
    #[serde(default)]
    pub mode: MidiMode,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Command {
    GetState,
    Add {
        uri: String,
        name: String,
    },
    Remove {
        id: String,
    },
    Move {
        id: String,
        offset: i32,
    },
    SetParameter {
        id: String,
        index: u32,
        value: f32,
        #[serde(default)]
        report: bool,
        #[serde(default)]
        relative: bool,
    },
    SetBypass {
        id: String,
        bypassed: bool,
    },
    SetMasterVolume {
        value: f32,
        #[serde(default)]
        report: bool,
        #[serde(default)]
        relative: bool,
    },
    LearnMidi {
        target: MidiTarget,
    },
    LearnRelativeMidi {
        target: MidiTarget,
    },
    ForgetMidi {
        target: MidiTarget,
    },
    CancelMidiLearn,
    SetPreset {
        bank: String,
        preset: String,
    },
    ShowUi {
        id: String,
    },
    Save,
    ImportGuitarix,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Message {
    Snapshot {
        state: RackState,
        catalog: Vec<CatalogPlugin>,
    },
    Status {
        status: String,
        detail: String,
    },
    Tuner {
        frequency: f32,
    },
    MidiCc {
        channel: u8,
        cc: u8,
        value: u8,
    },
    MidiSettings {
        bindings: Vec<MidiBinding>,
        learning: Option<MidiTarget>,
    },
    MasterVolume {
        value: f32,
    },
    ParameterValue {
        id: String,
        index: u32,
        value: f32,
    },
    Error {
        message: String,
    },
}
