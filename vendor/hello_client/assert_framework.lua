-- Assertion framework for Lua post-scripts.
--
-- Loaded once per Lua state; returns a factory. Each script run calls the
-- factory to get its own `expect`, `test`, `it`, `describe` and `results`,
-- which share one failure list for that run.
--
-- The assertion methods live in one shared table (M) and are bound to a
-- chain on first access, and failure messages are formatted only when an
-- assertion fails, so `expect(x)` costs one small table.

-- Language chain words that are no-ops (for readability only).
-- Access via dot notation: expect(x).to.be.equal(y)
local LANGUAGE_CHAINS = {
    to=true, be=true, been=true, is=true, that=true, which=true,
    has=true, have=true, at=true, of=true, same=true, does=true,
    still=true, also=true
}

-- Private chain fields (table keys, so they cannot clash with method names).
local ACTUAL, NEGATE, STATE = {}, {}, {}

-- Normalize arguments so assertion methods work with BOTH calling styles:
--   Dot call:   chain.method(expected)   -> a=expected, b=nil
--   Colon call: chain:method(expected)   -> a=chain(table), b=expected
-- When a is a table and b is non-nil we are in colon-call mode; return b.
local function arg(a, b)
    if type(a) == "table" and b ~= nil then return b end
    return a
end

-- Record the outcome of an assertion on chain c. The messages are format
-- strings filled with tostring(x), tostring(y), only when the check fails.
local function record(c, pass, msg, neg_msg, x, y)
    local negate = c[NEGATE]
    local failed = negate and pass or (not negate and not pass)
    if failed then
        local st = c[STATE]
        table.insert(st.failures,
            string.format(negate and neg_msg or msg, tostring(x), tostring(y)))
    end
end

local M = {}

-- ── Jest-style assertions ────────────────────────────────────────────────────
-- expect(x).toBe(y) / expect(x)["not"].toBe(y)

function M.toBe(c, a, b)
    local actual, expected = c[ACTUAL], arg(a, b)
    record(c, actual == expected,
        "expected %s to be %s", "expected %s NOT to be %s", actual, expected)
    return c
end

function M.toEqual(c, a, b)
    local actual, expected = c[ACTUAL], arg(a, b)
    record(c, actual == expected,
        "expected %s to equal %s", "expected %s NOT to equal %s", actual, expected)
    return c
end

function M.toContain(c, a, b)
    local actual, substr = c[ACTUAL], arg(a, b)
    local ok = type(actual) == "string" and string.find(actual, substr, 1, true) ~= nil
    record(c, ok,
        "expected '%s' to contain '%s'", "expected '%s' NOT to contain '%s'", actual, substr)
    return c
end

function M.toMatch(c, a, b)
    local actual, pattern = c[ACTUAL], arg(a, b)
    local ok = type(actual) == "string" and string.find(actual, pattern) ~= nil
    record(c, ok,
        "expected '%s' to match '%s'", "expected '%s' NOT to match '%s'", actual, pattern)
    return c
end

function M.toBeGreaterThan(c, a, b)
    local actual, n = c[ACTUAL], arg(a, b)
    record(c, type(actual) == "number" and actual > n,
        "expected %s > %s", "expected %s NOT > %s", actual, n)
    return c
end

function M.toBeGreaterThanOrEqual(c, a, b)
    local actual, n = c[ACTUAL], arg(a, b)
    record(c, type(actual) == "number" and actual >= n,
        "expected %s >= %s", "expected %s NOT >= %s", actual, n)
    return c
end

function M.toBeLessThan(c, a, b)
    local actual, n = c[ACTUAL], arg(a, b)
    record(c, type(actual) == "number" and actual < n,
        "expected %s < %s", "expected %s NOT < %s", actual, n)
    return c
end

function M.toBeLessThanOrEqual(c, a, b)
    local actual, n = c[ACTUAL], arg(a, b)
    record(c, type(actual) == "number" and actual <= n,
        "expected %s <= %s", "expected %s NOT <= %s", actual, n)
    return c
end

function M.toBeTruthy(c)
    local actual = c[ACTUAL]
    record(c, actual ~= nil and actual ~= false,
        "expected truthy, got %s", "expected falsy, got %s", actual)
    return c
end

function M.toBeFalsy(c)
    local actual = c[ACTUAL]
    record(c, actual == nil or actual == false,
        "expected falsy, got %s", "expected truthy, got %s", actual)
    return c
end

function M.toBeNil(c)
    local actual = c[ACTUAL]
    record(c, actual == nil, "expected nil, got %s", "expected non-nil, got nil", actual)
    return c
end
M.toBeNull = M.toBeNil

local function length_of(actual)
    if type(actual) == "string" or type(actual) == "table" then return #actual end
    return nil
end

function M.toHaveLength(c, a, b)
    local n, len = arg(a, b), length_of(c[ACTUAL])
    record(c, len == n,
        "expected length %s, got %s", "expected length NOT %s, got %s", n, len)
    return c
end

-- ── Chai-style assertions ────────────────────────────────────────────────────
-- expect(x).to.equal(y) / expect(x).to["not"].equal(y)
-- Note: Lua keywords (true/false/nil/not) require bracket access.

M.equal = M.toEqual
M.eql   = M.toEqual

function M.include(c, a, b)
    local actual, substr = c[ACTUAL], arg(a, b)
    local ok = false
    if type(actual) == "string" then
        ok = string.find(actual, substr, 1, true) ~= nil
    elseif type(actual) == "table" then
        for _, v in ipairs(actual) do
            if v == substr then ok = true; break end
        end
    end
    record(c, ok,
        "expected '%s' to include '%s'", "expected '%s' to not include '%s'", actual, substr)
    return c
end
M.contain = M.include

M.match = M.toMatch

function M.above(c, a, b)
    local actual, n = c[ACTUAL], arg(a, b)
    record(c, type(actual) == "number" and actual > n,
        "expected %s to be above %s", "expected %s to not be above %s", actual, n)
    return c
end
M.gt          = M.above
M.greaterThan = M.above

function M.least(c, a, b)
    local actual, n = c[ACTUAL], arg(a, b)
    record(c, type(actual) == "number" and actual >= n,
        "expected %s to be at least %s", "expected %s to not be at least %s", actual, n)
    return c
end
M.gte = M.least

function M.below(c, a, b)
    local actual, n = c[ACTUAL], arg(a, b)
    record(c, type(actual) == "number" and actual < n,
        "expected %s to be below %s", "expected %s to not be below %s", actual, n)
    return c
end
M.lt       = M.below
M.lessThan = M.below

function M.most(c, a, b)
    local actual, n = c[ACTUAL], arg(a, b)
    record(c, type(actual) == "number" and actual <= n,
        "expected %s to be at most %s", "expected %s to not be at most %s", actual, n)
    return c
end
M.lte = M.most

function M.a(c, a, b)
    local actual, typename = c[ACTUAL], arg(a, b)
    record(c, type(actual) == typename,
        "expected %s to be a %s", "expected %s to not be a %s", actual, typename)
    return c
end
M.an = M.a

function M.lengthOf(c, a, b)
    local n, len = arg(a, b), length_of(c[ACTUAL])
    record(c, len == n,
        "expected length %s, got %s", "expected length NOT %s, got %s", n, len)
    return c
end

function M.ok(c)
    local actual = c[ACTUAL]
    record(c, actual ~= nil and actual ~= false,
        "expected %s to be truthy", "expected %s to be falsy", actual)
    return c
end

function M.exist(c)
    local actual = c[ACTUAL]
    record(c, actual ~= nil, "expected %s to exist", "expected value to not exist", actual)
    return c
end

-- keyword names require bracket access: chain["true"](), chain["false"](), chain["nil"]()
M["true"] = function(c)
    local actual = c[ACTUAL]
    record(c, actual == true, "expected true, got %s", "expected not true, got %s", actual)
    return c
end

M["false"] = function(c)
    local actual = c[ACTUAL]
    record(c, actual == false, "expected false, got %s", "expected not false, got %s", actual)
    return c
end

M["nil"] = function(c)
    local actual = c[ACTUAL]
    record(c, actual == nil, "expected nil, got %s", "expected non-nil", actual)
    return c
end
M["null"] = M["nil"]

-- ── Chains ───────────────────────────────────────────────────────────────────
-- A chain is { [ACTUAL] = value, [NEGATE] = bool, [STATE] = run state }.
-- Reading a method name binds it to the chain (cached in the chain), a
-- language chain word returns the chain itself, and ["not"] returns a
-- negated chain.

local CHAIN_MT = {}

local function make_chain(actual, negate, st)
    return setmetatable({ [ACTUAL] = actual, [NEGATE] = negate, [STATE] = st }, CHAIN_MT)
end

CHAIN_MT.__index = function(c, key)
    local m = M[key]
    if m then
        local bound = function(a, b) return m(c, a, b) end
        rawset(c, key, bound)
        return bound
    end
    if LANGUAGE_CHAINS[key] then return c end
    if key == "not" then return make_chain(c[ACTUAL], not c[NEGATE], c[STATE]) end
    return nil
end

-- ── Per-run globals ──────────────────────────────────────────────────────────

return function()
    local st = { failures = {} }

    local function expect(actual)
        return make_chain(actual, false, st)
    end

    local function test(name, fn)
        local ok, err = pcall(fn)
        if not ok then
            table.insert(st.failures, name .. ": " .. tostring(err))
        end
    end

    local function describe(name, fn)
        local ok, err = pcall(fn)
        if not ok then
            table.insert(st.failures, name .. ": " .. tostring(err))
        end
    end

    local function results()
        local f = st.failures
        st.failures = {}
        return { pass = #f == 0, failures = f }
    end

    return { expect = expect, test = test, it = test, describe = describe, results = results }
end
