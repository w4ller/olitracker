#!/usr/bin/env node
/*
 * gen_fx06_transcript.js - freeze the 0x06 tick reference into a fixture.
 *
 * The ground truth is the asm side's `tools/emulate_fx06.js`, which executes
 * the real 6809 `oliv3_ProcessTick` and verifies it against its reference
 * model (`refTick` + `refFineTable`). This script extracts those two functions
 * **verbatim** from that file (no edit to the asm repository) and records a
 * deterministic scenario of `load` (record decode) and `tick` events into
 * `core/tests/fixtures/fx06_ticks.txt`. The Rust equivalence test replays the
 * same lines through `core::fx::FxState`, so CI needs no Node/asm checkout.
 *
 * Requires the sibling checkout ../olitracker3v_asm. Run:
 *   node tools/gen_fx06_transcript.js
 */
'use strict';

const fs = require('fs');
const path = require('path');

const ROOT = path.resolve(__dirname, '..');
const EMULATOR = path.resolve(ROOT, '..', 'olitracker3v_asm', 'tools', 'emulate_fx06.js');
const OUT = path.resolve(ROOT, 'core', 'tests', 'fixtures', 'fx06_ticks.txt');

function extractBlock(src, startMarker, endMarker) {
  const start = src.indexOf(startMarker);
  if (start < 0) throw new Error(`missing ${startMarker}`);
  const end = src.indexOf(endMarker, start + startMarker.length);
  if (end < 0) throw new Error(`missing end of ${startMarker}`);
  return src.slice(start, end + endMarker.length);
}

const src = fs.readFileSync(EMULATOR, 'utf8');
// `refTick` is top-level (closing brace at column 0); `refFineTable` is nested
// inside `main()` (closing brace at two spaces). Both bodies are self-contained.
const refTick = eval(`(${extractBlock(src, 'function refTick(state) {', '\n}\n')})`);
const refFineTable = eval(`(${extractBlock(src, '  function refFineTable(tab) {', '\n  }\n')})`);

const FINE_BASE = 0x8000;
const FINE_STEP = 64;
const FINE_PMAX = FINE_BASE + 95 * FINE_STEP;
const FREQ_ENTRIES = 97;
const FX_NONE = 0x03;
const NOTE_KEEP = 0xfe;
const LEGACY_KEEP = 0xff;
const CH2_OFF = 0x60;

// Deterministic synthetic table: value = 0x0100 + slot*0x0101, pause = 0.
const freq = new Array(FREQ_ENTRIES).fill(0);
for (let n = 0; n < 96; n++) freq[n] = (0x0100 + n * 0x0101) & 0xffff;
const fineTable = refFineTable(freq);

const noteBase = (note) => Math.min(FINE_BASE + note * FINE_STEP, FINE_PMAX);
const arpOffsets = (note, param) => {
  const lim = Math.max(0, 95 - note);
  return [0, Math.min(param >> 4, lim), Math.min(param & 0x0f, lim)];
};
const normFx = (t, p) => (t === 0 && p === 0 ? [FX_NONE, 0] : [t, p]);
const R = (note, ins, vol, fxType, fxParam, repeat = 0) => ({
  note, ins, vol, fxType, fxParam, repeat,
});

function makeChannel() {
  return {
    note: 0,
    noteBase: FINE_BASE,
    slidePtr: FINE_BASE,
    arpOff: [0, 0, 0],
    arpPhase: 0,
    fxType: FX_NONE,
    fxParam: 0,
    freq: 0,
    wavetable: false,
  };
}

// Mirrors oliv3_NextRow (documented in the player header).
function loadRecord(s, ch, rec, mode) {
  const ch2 = ch === 2;
  const [ft, fp] = normFx(rec.fxType, rec.fxParam);
  if (mode === 'sample') {
    s.fxType = FX_NONE;
    s.fxParam = 0;
    s.wavetable = false;
    if (rec.note === LEGACY_KEEP) {
      // continue: keep pitch/sample
    } else if (rec.note === CH2_OFF) {
      s.freq = 0;
    } else {
      s.note = rec.note;
      s.freq = freq[rec.note] || 0;
    }
    return;
  }
  s.fxType = ft;
  s.fxParam = fp;
  const volumeOnly = !ch2 && (rec.vol & 0x80) !== 0;
  const keep = rec.note === NOTE_KEEP || (ch2 && rec.note === LEGACY_KEEP);
  const off = ch2 && rec.note === CH2_OFF;
  const action = volumeOnly ? 'keep' : keep ? 'keep' : off ? 'off' : 'new';
  const baseNote = action === 'new' ? rec.note : s.note;
  if (ft === 0) s.arpOff = arpOffsets(baseNote, fp);
  if (action === 'new') {
    s.note = rec.note;
    s.noteBase = noteBase(rec.note);
    s.slidePtr = s.noteBase;
    s.freq = rec.note <= 96 ? freq[rec.note] || 0 : 0;
    s.arpPhase = 0;
    s.wavetable = true;
  } else if (action === 'off') {
    s.fxType = FX_NONE;
    s.freq = 0;
    s.wavetable = false;
  } else if (ch2 && !s.wavetable) {
    // A keep with no live wavetable note is ignored; keep the fx stage inert.
    s.fxType = FX_NONE;
  }
}

function runTick(s) {
  const r = refTick({
    fineTable,
    noteBase: s.noteBase,
    slidePtr: s.slidePtr,
    arpOff: s.arpOff,
    arpPhase: s.arpPhase,
    fxType: s.fxType,
    fxParam: s.fxParam,
    freq: s.freq,
  });
  s.freq = r.freq;
  s.arpPhase = r.phase;
  s.slidePtr = r.slidePtr;
}

const states = [makeChannel(), makeChannel(), makeChannel()];
const lines = [];
const emitLoad = (ch, rec, mode) => {
  loadRecord(states[ch], ch, rec, mode);
  lines.push(
    `load ${ch} ${rec.note} ${rec.ins} ${rec.vol} ${rec.fxType} ${rec.fxParam} ${rec.repeat} ${mode}`
  );
};
const emitTicks = (ch, n) => {
  for (let i = 0; i < n; i++) {
    runTick(states[ch]);
    const s = states[ch];
    lines.push(`tick ${ch} ${s.note} ${s.slidePtr} ${s.arpPhase} ${s.freq}`);
  }
};

// ch0: arp, keep with (0,0), slide up, volume-only keep.
emitLoad(0, R(48, 0, 15, 0x00, 0x25), 'wt');
emitTicks(0, 6);
emitLoad(0, R(NOTE_KEEP, 0, 14, 0x00, 0x00), 'wt');
emitTicks(0, 3);
emitLoad(0, R(60, 0, 14, 0x01, 7), 'wt');
emitTicks(0, 8);
emitLoad(0, R(0x00, 0x00, 0x80 | 5, 0x03, 0x00), 'wt');
emitTicks(0, 2);
// ch1: slide down, then arp on a new note.
emitLoad(1, R(36, 0, 15, 0x02, 10), 'wt');
emitTicks(1, 6);
emitLoad(1, R(48, 0, 15, 0x00, 0x12), 'wt');
emitTicks(1, 4);
// ch2: wavetable arp, sample trigger, OFF, continue, legacy keep (no live note).
emitLoad(2, R(43, 0x80, 14, 0x00, 0x34), 'wt');
emitTicks(2, 5);
emitLoad(2, R(48, 1, 14, 0x01, 5), 'sample');
emitTicks(2, 3);
emitLoad(2, R(CH2_OFF, 1, 14, 0x00, 0x00), 'sample');
emitTicks(2, 2);
emitLoad(2, R(LEGACY_KEEP, 1, 14, 0x00, 0x00), 'sample');
emitTicks(2, 2);
emitLoad(2, R(LEGACY_KEEP, 0x80, 14, 0x00, 0x00), 'wt');
emitTicks(2, 2);

const header = [
  '# Generated by tools/gen_fx06_transcript.js from',
  '# ../olitracker3v_asm/tools/emulate_fx06.js (refTick/refFineTable extracted verbatim).',
  '# Do not edit by hand: rerun the generator after an emulator/player change.',
  'freq ' + freq.join(' '),
  'ticks_per_row 6',
  'process_tick_cycles 311',
];
fs.mkdirSync(path.dirname(OUT), { recursive: true });
fs.writeFileSync(OUT, header.concat(lines).join('\n') + '\n');
console.log(`wrote ${OUT} (${lines.length} load/tick lines)`);

