# Active context

## Current state

Milestone 1 (skeleton) just created:

- Workspace, core (model/freq/volume/engine/th3 0x03/wav) + ui (eframe skeleton
  with transport panel: target, BPM, pattern length; pattern grid stub).
- docs/THOMSON_DAC.md and docs/TH3_FORMAT.md (authoritative references).
- .clinerules + memory bank initialized.

## Next steps (in order)

1. Run `cargo test -p thomtracker-core`; fix any compile issues. The export
   structure test validates sizes against docs/TH3_FORMAT.md.
2. Verify the 0x03 export of the demo song in the olitracker3v inspector
   (green banner expected), then on DCmoto with main.asm.
3. Milestone 2: real-time preview in ui via cpal, feeding Engine on the audio
   thread (song snapshot shared via Arc/Mutex or command channel — decide).
4. Milestone 3: pattern editor widget (keyboard-driven, Furnace-style).

## Open decisions

- Effect set for the tracker UI: start with 0x0D (break) and 0xF0 (BPM),
  which are the only ones the players understand today.
- Song file format: MessagePack via rmp-serde planned (serde not added yet).
