# Automation

Automation moves a control over time: a volume ride, a filter sweep, a send that opens on the
chorus.

## Lanes

The **A** button of a track's header lists what can move: volume, pan, mute, sends, and every
parameter of its effects, with a dot before what already has a curve. Choosing one opens the
automation editor, a large window over the timeline with the waveform behind the curve; the
selected tracks are there one under the other.

*Lanes under the track*, in the same menu, keeps the curves in sight in the timeline, where
**+** adds a lane; click one to draw it in the editor. A VCA has a volume lane, which moves every
track it controls.

The editor's tools are in its bar:

- **Pencil** ([[P]]): click to place a point, drag to draw freehand: the stroke replaces the points
  it passes over. Drag a point to move it, [[Alt]]+drag a segment to move it up or down with
  both of its points.
- **Selection** ([[S]]): click a point to select it, [[Shift]]+click to add to the selection, drag
  a rectangle around several. Drag the selection or a segment to move it; before the first point
  and after the last, the flat line moves that point. [[Alt]]+drag a segment to bend it: up, the
  curve bows upward; back to the middle, it becomes straight again.
- **Eraser** ([[E]]): click a point, or drag over points, to remove them.
- **Zoom** ([[Z]]): drag across a span to fill the view with it, click to zoom in,
  [[Alt]]+click to zoom out.

With the pencil and the selection:

- A point moves from where you grabbed it, without jumping under the pointer. Hold [[Shift]] to
  move it ten times more finely (the grid and the pulls are off), and [[Ctrl]] to change its
  value only, its time staying put.
- A moved value is pulled to the dashed line of the set value, to 0 dB (or the center for
  the pan), and to the values of the neighbouring points, so flat lines stay flat; a dashed
  line in the lane's colour shows the pull. Times snap to the grid, the clips and the markers as
  clips do.
- [[Delete]] removes the selected points, [[Alt]]+click the point clicked.
- Double-click a point to type its value: "-3.5", "-3.5 dB", "L 20", "2.4 kHz".
- Right-click a point for the shape of the curve to the next one (linear, smooth or step), for
  the selected points together. Right-click elsewhere to select or delete every point.
- Volume curves follow the fader's scale, finer around 0 dB.

View › *Master track in the timeline* shows the master at the top, under the ruler. Its volume
is its main row, taller than a lane (a fade at the end of the song); its **+** adds a lane for
a parameter of its effects. These rows are drawn in place, without tools: click to add a point,
drag a point, or a segment with both of its points, [[Alt]]+drag a segment to bend it,
[[Ctrl]]+drag to draw freehand, [[Shift]]+drag to select points. Hovering a row tells what a
click or a drag would do there; its lower edge makes it taller. Its automation mode is on its
strip in the mixer (Read by default). Its **M** and **Mono** are those of its strip. Right-click its
name to hide
it, the empty space under the track headers to show it again; the same option is in
Preferences › Appearance.

## Modes

The mode button beside the pan (**Read**, **Touch**...) decides what moving a control does:

| Mode | Behaviour |
|---|---|
| **Off** | the lanes are ignored |
| **Read** | the lanes play |
| **Touch** | writes while you move a control, returns to the lane when you let go |
| **Latch** | writes while you move a control, keeps the last value until playback stops |
| **Write** | records every control while playing |
| **Trim** | offsets the existing curve |

While you hold an automated control in Read, it follows your hand; it gives the control back to
the lane when you let go.

