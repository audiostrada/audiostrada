//! AudioStrada project model, undo/redo and versioned serialization.

pub mod audio_edit;
pub mod automation;
pub mod autosave;
pub mod base64;
pub mod console;
pub mod edit;
pub mod file;
pub mod groups;
pub mod history;
pub mod legacy;
pub mod model;
pub mod names;
pub mod prepare;
pub mod profile;
pub mod routing;
pub mod scratch;
pub mod section;
pub mod snapshot;
pub mod template;
pub mod tempo;
pub mod vst3_id;

pub use file::{ProjectError, ProjectPaths};
pub use history::History;
pub use model::{
    Branch, ClickSound, Clip, ClipId, ControlPoint, FadeShape, Frozen, Insert, InsertId, Marker,
    MarkerId, Master, MetronomeSettings, MidiMapping, Monitoring, Note, Playlist, PluginOutput,
    Prepared, Project, RecordSource, ReferenceTrack, Source, SourceId, TakeInfo, Track, TrackId,
    TrackKind, TrackSend, parse_variant, variant_path,
};
