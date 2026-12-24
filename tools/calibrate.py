#!/usr/bin/env python3
"""Tempo calibration report for olitracker's timing profiles.

This mirrors the per-variant constants in ``core/src/engine.rs`` (``Timing``) and
reports, over a BPM grid:

1. the player's **effective BPM** for the current (FROZEN, ``Legacy``)
   ``samples_per_row`` -- what the 6809 player really plays, including the
   ``NextRow`` overhead; and
2. the same for the opt-in ``Exact`` mode, which picks ``samples_per_row`` so the
   player's real row time matches the ideal row duration.

It also exercises the profile tuning fields ``tick_tuning`` / ``overhead_tuning``
(default 1.0, do not affect the frozen export). Copy any non-unity value into
``Timing`` only after a real-hardware measurement.

The anchor check (775/622/938 samples per row at 120 BPM) fails loudly if these
mirrored constants drift from ``engine.rs``.

Usage:
    python3 tools/calibrate.py
    python3 tools/calibrate.py --bpms 60,120,180,240
    python3 tools/calibrate.py --tick-tuning 1.002 --overhead-tuning 0.99
    python3 tools/calibrate.py --solve-tick-tuning
"""

import argparse
import math

# --- Mirrors of core/src/engine.rs::Timing::for_target -----------------------
# Keep in sync with engine.rs. The anchor check below guards the drift.
VARIANTS = {
    0x03: dict(
        label="0x03  main.asm          3ch",
        c_loop=127.0, overhead=382.0, tempo_comp=0.79, use_floor=False,
        tick=160.0, row_overhead=303.5,
    ),
    0x04: dict(
        label="0x04  main_pcm_loop.asm 2ch+PCM",
        c_loop=200.0, overhead=427.0, tempo_comp=1.0, use_floor=True,
        tick=200.0, row_overhead=390.5,
    ),
    0x05: dict(
        label="0x05  main_simple.asm   3ch",
        c_loop=105.0, overhead=300.0, tempo_comp=0.79, use_floor=False,
        tick=130.0, row_overhead=177.0,
    ),
}

# Expected Legacy (frozen) samples_per_row at 120 BPM (from engine.rs tests).
ANCHORS_120 = {0x03: 775, 0x04: 622, 0x05: 938}

# 0x06 is deliberately absent from VARIANTS/ANCHORS_120: it has no external
# reference export to calibrate against (authored 0x06 exports through the Rust
# serializer, Decision 27) and an imported file carries its own row length in
# the tempo table. Authored 0x06 mirrors the 0x04 Legacy formula in engine.rs,
# but there is no exported bin to calibrate against. Report it as such.
UNCALIBRATED = {
    0x06: "0x06  main_pcm_loop_fx06.asm 2ch+PCM/wavetable, 6 ticks/row "
          "(experimental export; imported tempo table, authored mirrors 0x04)",
}

DEFAULT_BPMS = [60, 90, 100, 120, 140, 150, 180, 240]


def rust_round(x: float) -> int:
    """f64::round semantics: round half away from zero."""
    return math.floor(x + 0.5) if x >= 0.0 else math.ceil(x - 0.5)


def ideal_row_cycles(bpm: float) -> float:
    return 60.0 * 1_000_000.0 / (bpm * 4.0)


def legacy_spr(v: dict, bpm: float) -> int:
    row = ideal_row_cycles(bpm)
    raw = ((row - v["overhead"]) / v["c_loop"]) * v["tempo_comp"]
    val = math.floor(raw) if v["use_floor"] else rust_round(raw)
    return int(min(max(val, 1), 65535))


def exact_spr(v: dict, bpm: float, tick_tuning: float, overhead_tuning: float) -> int:
    ideal = ideal_row_cycles(bpm)
    tick = v["tick"] * tick_tuning
    over = v["row_overhead"] * overhead_tuning
    raw = (ideal - over) / tick
    return int(min(max(rust_round(raw), 1), 65535))


def effective_bpm(v: dict, spr: int, tick_tuning: float, overhead_tuning: float) -> float:
    row_cycles = spr * (v["tick"] * tick_tuning) + v["row_overhead"] * overhead_tuning
    return 15_000_000.0 / row_cycles


def check_anchors() -> None:
    bad = []
    for vid, v in VARIANTS.items():
        got = legacy_spr(v, 120)
        if got != ANCHORS_120[vid]:
            bad.append(f"0x{vid:02x}: Legacy spr@120 = {got}, expected {ANCHORS_120[vid]}")
    if bad:
        raise SystemExit(
            "calibrate.py constants drifted from core/src/engine.rs::Timing:\n  "
            + "\n  ".join(bad)
            + "\nUpdate VARIANTS/ANCHORS_120 to match engine.rs."
        )


def report(bpms, tick_tuning, overhead_tuning) -> None:
    print(
        "olitracker tempo calibration  "
        f"(tick_tuning={tick_tuning:g}, overhead_tuning={overhead_tuning:g})"
    )
    print("effective_bpm = 15e6 / (samples_per_row * tick + row_overhead)\n")

    for vid, v in VARIANTS.items():
        print(f"[0x{vid:02x}] {v['label']}")
        print(
            f"  {'BPM':>4} | {'LG spr':>6} {'LG bpm':>8} {'err%':>7} "
            f"| {'EX spr':>6} {'EX bpm':>8} {'err%':>7}"
        )
        max_lg = 0.0
        max_ex = 0.0
        for bpm in bpms:
            lg = legacy_spr(v, bpm)
            lg_bpm = effective_bpm(v, lg, tick_tuning, overhead_tuning)
            lg_err = (lg_bpm - bpm) / bpm * 100.0
            ex = exact_spr(v, bpm, tick_tuning, overhead_tuning)
            ex_bpm = effective_bpm(v, ex, tick_tuning, overhead_tuning)
            ex_err = (ex_bpm - bpm) / bpm * 100.0
            max_lg = max(max_lg, abs(lg_err))
            max_ex = max(max_ex, abs(ex_err))
            print(
                f"  {bpm:>4g} | {lg:>6} {lg_bpm:>8.2f} {lg_err:>+7.2f} "
                f"| {ex:>6} {ex_bpm:>8.2f} {ex_err:>+7.2f}"
            )
        print(f"  max |err|: Legacy {max_lg:.2f}%   Exact {max_ex:.2f}%\n")

    for vid, label in UNCALIBRATED.items():
        print(f"[0x{vid:02x}] {label}")
        print("  not calibrated: imported files store samples/row in their "
              "tempo table; authored 0x06 mirrors 0x04 (no exported bin)\n")


def solve_tick_tuning(bpms) -> None:
    """Per variant, find the tick_tuning minimizing the worst Exact-mode error."""
    print("Solving best tick_tuning for Exact mode (grid 0.98..1.02, step 0.0005):")
    steps = int(round((1.02 - 0.98) / 0.0005))
    for vid, v in VARIANTS.items():
        best_t, best_err = 1.0, float("inf")
        for i in range(steps + 1):
            t = 0.98 + i * 0.0005
            worst = 0.0
            for bpm in bpms:
                spr = exact_spr(v, bpm, t, 1.0)
                worst = max(worst, abs((effective_bpm(v, spr, t, 1.0) - bpm) / bpm * 100.0))
            if worst < best_err:
                best_t, best_err = t, worst
        default_err = max(
            abs((effective_bpm(v, exact_spr(v, bpm, 1.0, 1.0), 1.0, 1.0) - bpm) / bpm * 100.0)
            for bpm in bpms
        )
        note = "(default 1.0 already optimal)" if abs(best_t - 1.0) < 1e-9 else ""
        print(
            f"  0x{vid:02x}: best tick_tuning={best_t:.4f} "
            f"-> max |err| {best_err:.3f}%  (default 1.0: {default_err:.3f}%) {note}"
        )
    print()


def main() -> None:
    parser = argparse.ArgumentParser(
        description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter
    )
    parser.add_argument(
        "--bpms",
        default=",".join(str(b) for b in DEFAULT_BPMS),
        help="comma-separated BPM values (default: %(default)s)",
    )
    parser.add_argument(
        "--tick-tuning", type=float, default=1.0, help="tick_cycles multiplier (default 1.0)"
    )
    parser.add_argument(
        "--overhead-tuning", type=float, default=1.0, help="row_overhead multiplier (default 1.0)"
    )
    parser.add_argument(
        "--solve-tick-tuning", action="store_true", help="search the best tick_tuning for Exact mode"
    )
    args = parser.parse_args()

    bpms = [float(x) for x in args.bpms.split(",") if x.strip()]
    check_anchors()
    report(bpms, args.tick_tuning, args.overhead_tuning)
    if args.solve_tick_tuning:
        solve_tick_tuning(bpms)


if __name__ == "__main__":
    main()
