-- Uimori server/risu/risu-native-lua.ts delegates PRNG to Lua 5.4 and uses a UTC-only clock.
local _seed, state, now = ...
local raw_random, raw_randomseed = math.random, math.randomseed
local rng_seeded = false

local function init_rng(value)
  if value == nil then value = state end
  raw_randomseed(math.tointeger(value) or math.floor(tonumber(value) or 1))
  rng_seeded = true
end

function math.randomseed(value)
  init_rng(value)
end

function math.random(first, last)
  if not rng_seeded then init_rng(state) end
  if first == nil and last == nil then return raw_random() end
  local lo, hi
  if last == nil then
    lo, hi = 1, math.tointeger(first)
  else
    lo, hi = math.tointeger(first), math.tointeger(last)
  end
  -- A signed subtraction can wrap for endpoints on opposite sides of zero.
  if not lo or not hi or hi < lo or hi - lo < 0 or hi - lo > 281474976710656 then
    error("RISU_NATIVE_RANDOM_ARGUMENT", 0)
  end
  return raw_random(lo, hi)
end

local function days(y, m, d)
  if m <= 2 then y, m = y - 1, m + 12 end
  return 365*y + y//4 - y//100 + y//400 + (153*(m-3)+2)//5 + d - 719469
end

local function parts(t)
  local n = math.floor(tonumber(t) or 0)
  local day = n // 86400
  local z = day + 719468
  local era, r = z // 146097, z % 146097
  local y = (r - r//1460 + r//36524 - r//146096) // 365
  local doy = r - (365*y + y//4 - y//100)
  local mp = (5*doy + 2) // 153
  local d = doy - (153*mp + 2)//5 + 1
  local m = mp < 10 and mp + 3 or mp - 9
  y = y + 400*era + (m <= 2 and 1 or 0)
  return {
    year=y, month=m, day=d, hour=n//3600%24, min=n//60%60, sec=n%60,
    wday=(day+4)%7+1, yday=day-days(y,1,1)+1, isdst=false,
  }
end

os = {
  clock = function() return 0 end,
  difftime = function(a, b) return (tonumber(a) or 0) - (tonumber(b) or 0) end,
  time = function(t)
    if t == nil then return now end
    if type(t) ~= "table" then error("RISU_NATIVE_TIME_ARGUMENT", 0) end
    local function field(k, default) return math.floor(tonumber(t[k]) or default) end
    local day = days(field("year", 1970), field("month", 1), field("day", 1))
    return day * 86400 + field("hour", 12)*3600 + field("min", 0)*60 + field("sec", 0)
  end,
  date = function(fmt, epoch)
    local t = parts(epoch == nil and now or epoch)
    if fmt == "*t" or fmt == "!*t" then return t end
    local function pad(n) return string.format("%02d", n) end
    local v = {
      Y=string.format("%04d", t.year), y=pad(t.year%100), m=pad(t.month), d=pad(t.day),
      H=pad(t.hour), M=pad(t.min), S=pad(t.sec), w=tostring(t.wday-1),
      j=string.format("%03d", t.yday), ["%"]="%",
    }
    v.F, v.T = v.Y.."-"..v.m.."-"..v.d, v.H..":"..v.M..":"..v.S
    v.x, v.X, v.c = v.F, v.T, v.F.." "..v.T
    return ((fmt or "%c"):gsub("^!", ""):gsub("%%(.)", v))
  end,
}

return function()
  if rng_seeded then
    return raw_random(0, 0x7fffffffffffffff)
  end
  return state
end
