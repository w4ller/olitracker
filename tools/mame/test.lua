emu.wait(0.2)
local cpu = manager.machine.devices[":maincpu"]
local mem = cpu.spaces["program"]
local path = os.getenv("FX06_FIXTURE") or "core/tests/fixtures/spike_6809_main_pcm_loop_fx06.bin"
local out = os.getenv("FX06_TRACE") or "tools/mame/dac_trace.txt"
-- MAME 0.289 opens `trace >>file` with in|out|ate, so the file must already
-- exist or the open fails with "Error opening file '>>...'" and no trace is
-- written. Create it once without truncating existing contents.
local tf = assert(io.open(out, "a")); tf:close()
local f = assert(io.open(path, "rb"))
local data = f:read("*a"); f:close()
for i = 1, #data do mem:write_u8(0x2100 + i - 1, data:byte(i)) end
cpu.state["PC"].value = 0x2100
cpu.state["S"].value  = 0x5FF0
cpu.debug:wpset(cpu.spaces["program"], "w", 0xA7CD, 1, "", 'trace >>' .. out .. '; tracelog "%d %04x %02x\\n", totalcycles, pc, wpdata; g')
cpu.debug:go()
