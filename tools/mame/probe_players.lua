local tag = os.getenv("PROBE_TAG") or "v03"
local base = tonumber(os.getenv("PROBE_BASE"), 16)
local entry = tonumber(os.getenv("PROBE_ENTRY"), 16)
local song_end = tonumber(os.getenv("PROBE_SONG_END"), 16) -- last song byte (inclusive)
local fixture = os.getenv("PROBE_FIXTURE")
assert(base and entry and song_end and fixture, "missing PROBE_* env")

local summary = "/tmp/probe_" .. tag .. "_summary.txt"
local trace = "/tmp/probe_" .. tag .. "_events.trace"
local tf = assert(io.open(trace, "a")); tf:close()
local out = assert(io.open(summary, "w"))
local function w(fmt, ...) out:write(string.format(fmt, ...)); out:flush() end

emu.wait(0.2)
local cpu = manager.machine.devices[":maincpu"]
local mem = cpu.spaces["program"]
local function rd(a) return mem:read_u8(a) end
local function st(a, v) mem:write_u8(a, v) end
local function cpu_state()
  return string.format("PC=%04X S=%04X U=%04X X=%04X Y=%04X DP=%02X A=%02X B=%02X CC=%02X",
    cpu.state["PC"].value, cpu.state["S"].value, cpu.state["U"].value,
    cpu.state["X"].value, cpu.state["Y"].value,
    cpu.state["DP"].value, cpu.state["A"].value, cpu.state["B"].value, cpu.state["CC"].value)
end

w("tag=%s base=%04X entry=%04X song_end=%04X fixture=%s\n", tag, base, entry, song_end, fixture)
w("after_wait %s\n", cpu_state())
w("gate_read A7E4=%02X A7E5=%02X A7E6=%02X A7E7=%02X\n", rd(0xA7E4), rd(0xA7E5), rd(0xA7E6), rd(0xA7E7))
w("vreg_read A7DA..A7DD=%02X %02X %02X %02X\n", rd(0xA7DA), rd(0xA7DB), rd(0xA7DC), rd(0xA7DD))
w("key_mem 0000=%02X 2000=%02X 4000=%02X 6000=%02X 8000=%02X 9FFF=%02X A000=%02X B000=%02X F000=%02X\n",
  rd(0x0000), rd(0x2000), rd(0x4000), rd(0x6000), rd(0x8000), rd(0x9FFF), rd(0xA000), rd(0xB000), rd(0xF000))

-- ---- bank / gate calibration (state restored) ----
local function map_probe(label)
  local a2, a0, a4 = rd(0x2000), rd(0x0000), rd(0x4000)
  local v6, v8 = rd(0x6000), rd(0x8000)
  st(0x6000, 0x5A)
  local a2_w = rd(0x2000)
  local v6_r = rd(0x6000)
  st(0x6000, v6)
  st(0x8000, 0xA5)
  local a0_w = rd(0x0000)
  local a4_w = rd(0x4000)
  local v8_r = rd(0x8000)
  st(0x8000, v8)
  st(0x2000, a2); st(0x0000, a0); st(0x4000, a4)
  w("%s pre 2000=%02X 0000=%02X 4000=%02X 6000=%02X 8000=%02X | w6000: 2000=%02X 6000=%02X | w8000: 0000=%02X 4000=%02X 8000=%02X\n",
    label, a2, a0, a4, v6, v8, a2_w, v6_r, a0_w, a4_w, v8_r)
  return a2_w == 0x5A, a4_w == 0xA5, a0_w == 0xA5
end

local reg_ram = rd(0xA7E5)
local aliases_6000_2000, aliases_8000_4000, aliases_8000_0000 = map_probe("map_current")
w("gate_cal initial_reg_ram=%02X aliases_6000_2000=%s aliases_8000_4000=%s aliases_8000_0000=%s\n",
  reg_ram, tostring(aliases_6000_2000), tostring(aliases_8000_4000), tostring(aliases_8000_0000))

-- Controlled write to $A7E5 to see whether the $A7E7 bit4 gate is open.
st(0xA7E5, 0x01)
local g1_alias = map_probe("map_after_reg1")
local reg1_read = rd(0xA7E5)
st(0xA7E5, reg_ram)
local g2_alias = map_probe("map_after_restore")
local regrest_read = rd(0xA7E5)
w("gate_cal reg_ram read after write(1)=%02X after restore=%02X | alias_6000_2000 with reg=1: %s ; after restore: %s\n",
  reg1_read, regrest_read, tostring(g1_alias), tostring(g2_alias))

local gate_open = g1_alias
local observed_bank = gate_open and (reg_ram & 7) or 0
w("gate_cal gate_open=%s observed_bank=%d\n", tostring(gate_open), observed_bank)

-- ---- RAM ceiling probes ----
local top9_save = rd(0x9FFF)
st(0x9FFF, 0x5A)
local top9_rb = rd(0x9FFF)
st(0x9FFF, top9_save)
local a000_save = rd(0xA000)
st(0xA000, 0x5A)
local a000_rb = rd(0xA000)
st(0xA000, a000_save)
w("ceiling 9FFF: saved=%02X wrote=5A read=%02X (RAM=%s) ; A000: saved=%02X wrote=5A read=%02X (RAM=%s)\n",
  top9_save, top9_rb, tostring(top9_rb == 0x5A), a000_save, a000_rb, tostring(a000_rb == 0x5A))

-- ---- pre-load snapshot above song end ----
local nonff, first_ff, last_ff, sample = 0, nil, nil, {}
for a = song_end + 1, 0x9FFF do
  local v = rd(a)
  if v ~= 0xFF then
    nonff = nonff + 1
    if not first_ff then first_ff = a end
    last_ff = a
    if #sample < 8 then sample[#sample + 1] = string.format("%04X=%02X", a, v) end
  end
end
w("preload_above_song range=%04X..9FFF nonFF=%d first=%s last=%s samples=%s\n",
  song_end + 1, nonff, first_ff and string.format("%04X", first_ff) or "-",
  last_ff and string.format("%04X", last_ff) or "-", table.concat(sample, ","))

-- ---- load fixture ----
local f = assert(io.open(fixture, "rb")); local data = f:read("*a"); f:close()
for i = 1, #data do st(base + i - 1, data:byte(i)) end
local mismatch = 0
for i = 1, #data do
  if rd(base + i - 1) ~= data:byte(i) then mismatch = mismatch + 1 end
end
local S0 = cpu.state["S"].value
w("fixture bytes=%d loaded=%04X..%04X readback_mismatch=%d S0=%04X\n", #data, base, base + #data - 1, mismatch, S0)
-- paint stack region below code/S0 with sentinel
if observed_bank ~= 1 then
  for a = 0x2000, 0x20FF do st(a, 0xEE) end
  w("stack_painted 2000..20FF sentinel=EE\n")
else
  w("stack_paint SKIPPED (bank1 would alias 6000..60FF)\n")
end

-- ---- watchpoints ----
local function act(prefix, extra)
  return 'trace >>' .. trace .. '; tracelog "' .. prefix .. ' %d %04x %02x' ..
         (extra or '') .. ' S=%04x\\n", totalcycles, pc, wpdata' ..
         (extra and ', wpaddr' or '') .. ', s; trace off; g'
end
cpu.debug:wpset(mem, "w", 0xA7CD, 1, "", act("DAC"))
cpu.debug:wpset(mem, "w", 0xA7E4, 4, "", act("GATE", ' addr=%04x'))
cpu.debug:wpset(mem, "w", 0xA7DA, 4, "", act("VREG", ' addr=%04x'))
cpu.debug:wpset(mem, "w", song_end + 1, 0x9FFF - song_end, "", act("HIGH", ' addr=%04x'))

cpu.state["PC"].value = entry
w("start %s\n", cpu_state())
cpu.debug:go()

local s_min, s_max = S0, S0
for i = 1, 8 do
  emu.wait(0.02)
  local s = cpu.state["S"].value
  if s < s_min then s_min = s end
  if s > s_max then s_max = s end
  w("sample %d %s\n", i, cpu_state())
end

-- stack painted region analysis
local lo, hi, changed = 0xFFFF, -1, 0
for a = 0x2000, 0x20FF do
  local v = rd(a)
  if v ~= 0xEE then
    changed = changed + 1
    if a < lo then lo = a end
    if a > hi then hi = a end
  end
end
w("final %s\n", cpu_state())
w("sampled_S min=%04X max=%04X\n", s_min, s_max)
w("stack_painted_changed bytes=%d lo=%04X hi=%04X\n", changed, lo, hi)
w("gate_after A7E4=%02X A7E5=%02X A7E6=%02X A7E7=%02X\n", rd(0xA7E4), rd(0xA7E5), rd(0xA7E6), rd(0xA7E7))
w("vreg_after A7DA..A7DD=%02X %02X %02X %02X\n", rd(0xA7DA), rd(0xA7DB), rd(0xA7DC), rd(0xA7DD))
out:close()
