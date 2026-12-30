//! Where the timeline shows a time, a clip or an automation point, for what uses the mouse on
//! it: the tests and the acceptance suite (see `crate::probe`).

use super::*;

impl TimelineView {
    pub(super) fn scale(&self) -> Scale {
        Scale {
            left: self.lanes_rect.left(),
            scroll: self.scroll,
            zoom: self.zoom,
        }
    }

    /// The top and the height of a track's clips, if it is shown.
    pub(super) fn shown_row(&self, track: TrackId) -> Option<(f32, f32)> {
        let doc = self.doc.borrow();
        let tracks = &doc.project().tracks;
        let row = self
            .rows
            .iter()
            .position(|r| tracks.get(r.0).is_some_and(|t| t.id == track))?;
        let top = self.lanes_rect.top() + self.tops.get(row)? - self.scroll_y;
        Some((top, *self.heights.get(row)?))
    }

    /// The clips of a track between two times.
    pub(crate) fn clips_area(&self, track: TrackId, start: u64, end: u64) -> Option<Rect> {
        let (top, height) = self.shown_row(track)?;
        let scale = self.scale();
        Some(Rect::from_min_max(
            pos2(scale.x(start), top),
            pos2(scale.x(end), top + height),
        ))
    }

    /// A time on one of a track's takes.
    pub(crate) fn take_place(&self, track: TrackId, take: usize, time: u64) -> Option<Pos2> {
        let (top, clips) = self.shown_row(track)?;
        let below = (take as f32 + 0.5) * TAKE_HEIGHT;
        Some(pos2(self.scale().x(time), top + clips + below))
    }

    /// A time in the audio editor, if it is open (see `AudioEditor::place`).
    pub(crate) fn audio_editor_at(&self, time: u64, height: f32) -> Option<Pos2> {
        self.audio.as_ref().map(|editor| editor.place(time, height))
    }

    pub(crate) fn ruler_at(&self, time: u64) -> Pos2 {
        pos2(self.scale().x(time), self.ruler_rect.bottom() - 6.0)
    }

    /// A time and a value on the lane called `name` of a track: in the automation editor if it
    /// is open, else under the track.
    pub(crate) fn lane_at(
        &self,
        track: TrackId,
        name: &str,
        time: u64,
        value: f32,
    ) -> Option<Pos2> {
        let (_, rect, info) = self.lane_rects.iter().rev().find(|(key, _, info)| {
            matches!(key, automation::LaneKey::Track(t, _) if t == &track) && info.name == name
        })?;
        let scale = match &self.auto_editor {
            Some(editor) => editor.scale(rect.left()),
            None => self.scale(),
        };
        Some(pos2(scale.x(time), gestures::value_y(*rect, value, info)))
    }
}
