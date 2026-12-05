# Project brief — thomtracker

Furnace-style music tracker in Rust, cross-platform (Windows/macOS/Linux),
targeting 6-bit DAC retro machines: Thomson MO6/TO8 first, Tandy Colour
Computer later.

Core features (user requirements):

- Internal 6-bit DAC simulation faithful to the Thomson hardware.
- Instruments: 256-byte wavetable OR PCM sample (max $FFFF bytes).
- Wavetable editor: hex byte view + drawable waveform.
- Sample editor: load any audio file, trim, edit, auto-convert to the
  required bit depth (0..=21 DAC steps).
- Tracker UI: 2/3/4 channels depending on the export target, with note,
  instrument, volume and effect columns.
- Transport UI: BPM, speed, pattern length.

Key relationship: thomtracker replaces the Furnace-side composition step of
the olitracker3v project, exporting the same TH3 `.bin` variants so the
released 6809 players and the HTML inspector remain usable unchanged.
