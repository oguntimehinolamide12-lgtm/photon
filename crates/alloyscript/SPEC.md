# AlloyScript Specification

AlloyScript is a small, dynamically-typed scripting language with a
zero-dependency Rust interpreter. This document describes the shipped
semantics; anything not listed here is an error, not a feature.

## Values

- Integers (`i64`): `42`, `-7` (prefix minus); radix forms `0xRRGGBB`,
  `0b1010`, `0o777`; underscores allowed as separators (`1_000_000`)
- Strings: `"text"`, `` `text` ``, or `'text'` (all equivalent), with
  escapes `\n \t \r \0 \\ \" \xNN \uXXXX \u{...}` and `\${` for a literal
  `${`; unknown escapes yield the escaped character literally.
  Interpolation `"hi ${name}!"` evaluates embedded expressions (brace
  depth tracked). Unterminated strings run to EOF.
- Booleans: `true`, `false`; `null` literal (`undefined` accepted as an
  alias)
- Floats (`f64`): `1.5`, `2.0`, `1e3`. Int/float arithmetic promotes to
  float; comparisons and `==` work across both.
- Records: `{x: 1, y: 2}` — named fields via `.field` or `["field"]`;
  field access on a missing field is an error
- Arrays: `[1, 2, 3]`, heterogeneous, indexed from 0
- Functions: first-class closures with lexical scoping
- `null`: result of `if` without else on a false condition, `print`, loops

## Statements & expressions

- `let name = expr;` — declare (rebinding with `let` in the same scope
  shadows the previous value)
- `name = expr;` — assign to an existing binding in this or an enclosing
  scope; assigning an undeclared name is an error
- `return expr;` — exit the enclosing function/program early
- `if (cond) { ... } else if (cond) { ... } else { ... }` — expression;
  truthiness: only `false` and `null` are falsy. `else if` chains nest
- `cond ? a : b` — ternary expression
- `while (cond) { ... }` and `loop { ... }` (infinite; exit via `break`)
  — statements
- `for (name in iterable) { ... }` and `for (index, name in iterable)` —
  statements; iterable is an array (elements), string (characters),
  record (keys, sorted), or integer `n` (values `0..n`); loop variables
  are (re)bound per iteration in the current environment
- Destructuring: `let [a, ...rest] = array;`, `let {x, y: z, ...rest} =
  record;`, and assignment form `[a, b] = arr;` / `{x, y} = rec;`
  (names must already be declared). Array patterns match strings
  (per-character) too; record patterns bind missing fields to `null`;
  literal pattern elements assert deep equality. `_` binds nothing
- `break;` / `continue;` — loop control; outside a loop (or crossing a
  function boundary) they are errors
- `try { ... } catch (e) { ... }` — statement; runtime errors in the try
  block bind `e` (the error message string) in the current environment
  and run the catch block. `return`/`break`/`continue` propagate normally
- `import "path.as";` — statement; parses and evaluates the file in the
  current environment (shared globals, no namespace isolation). Import
  cycles and missing files are errors. Paths resolve against the host
  process working directory
- Operators by precedence (low→high): assignment (below), ternary `?:`,
  pipe `|>` (below), `??`, `||`, `&&`, `|`, `^`, `&`, `== !=`,
  `< > <= >=` and `in`, `<< >>`, `+ -`, `* / %`, ranges `..`/`..=`, `**`
  (right-associative), prefix `! - + ~`, postfix `++ --`, call/index/
  member (incl. optional `?.`). Word forms `and`/`or`/`not` alias
  `&&`/`||`/`!`. `&&`/`||` short-circuit and return booleans; `??`
  returns the left value unless it is `null`. `+` concatenates strings
  and arrays; `==`/`!=` are deep structural equality for every value
  type; strings order lexicographically; `x in coll` tests array
  membership (deep), substring, or record-key presence. Bitwise ops
  (`& | ^ ~ << >>`) are integer-only (shifts 0..64). `**` keeps ints
  when the exponent is a non-negative int that fits, else floats.
  Prefix `-` binds looser than `**` (`-2**2 == -4`) but tighter than
  ranges (`-1..3` is the range from -1). Division/modulo by zero is
  an error
- Assignment targets: identifiers, indexes (`a[i]`, `a.b[i]`), and
  fields (`r.x`, `r.sub.x`) — intermediate values are cloned, mutated,
  and written back to the root variable. Compound forms `+= -= *= /=
  %=` and prefix/postfix `++ --` work on all three target kinds.
  Assigning through `?.` is an error. Record field assignment may
  create new fields
- `match (value) { pattern when guard => expr, ..., _ => expr }` —
  expression; patterns are literals, names (bind), `_` (ignore), array
  and record patterns (as in destructuring, incl. `...rest`); arms are
  tried in order, guards see the arm's bindings; no matching arm is an
  error ("non-exhaustive match")
- Pipe: `value |> f(a)` ≡ `f(value, a)`, `value |> f` ≡ `f(value)`;
  chains left-to-right at the lowest precedence above assignment
- Ranges: `1..4` → `[1, 2, 3]`, `1..=3` → `[1, 2, 3]`, descending works
  too (`4..1` → `[4, 3, 2]`); >100001 elements is an error
- Comments: `//` to end of line, `/* ... */` blocks. Semicolons after
  statements optional where unambiguous; trailing commas allowed in
  array/record/call/parameter lists

## Functions

`let add = fn(x, y) { x + y; };` — closures capture their defining
environment by reference; recursion works because the function name is
bound in that same environment. Wrong arity is an error. Calls of
non-functions are errors.

- Defaults: `fn(x, y = x * 2)` — parameters with defaults must come
  last; defaults evaluate at call time in the call frame (earlier
  parameters are visible)
- Variadic: `fn(x, ...rest)` binds extra arguments as an array;
  `fn(...xs)` collects everything
- Arrow bodies: `fn(x) => x * 2` is a function whose body returns the
  expression
- Spread: `[..., 1]` in array literals and `f(...args)` in calls splice
  array elements (or string characters); spreading anything else is
  an error

## Builtins

- `print(value, ...)` — appends each argument's display form to the
  host-visible output list; returns `null`
- `len(string|array)` → integer
- `type(value)` → `"INTEGER" | "BOOLEAN" | "STRING" | "ARRAY" | "FUNCTION" | "BUILTIN" | "NAMESPACE" | "NULL" | "RETURN_VALUE" | "BREAK" | "CONTINUE"`
- `assert(cond[, message])` — `null` when true; error otherwise
- `locals()` → sorted array of `"name=value"` strings visible in scope
- Strings: `upper(s)`, `lower(s)`, `trim(s)`, `contains(s, sub)`,
  `replace(s, from, to)`, `split(s, sep)` → array (empty sep splits
  into characters), `join(array, sep)` → string (display form of items)
- Math: `abs/min/max` (int or float), `sin cos tan sqrt pow` → FLOAT,
  `floor ceil round` → INTEGER, `pi()`, `tau()`
- JSON: `json_parse(text)` → value (records/arrays/strings/numbers/
  booleans/null; nesting cap 256), `json_stringify(value)` → text
  (record keys sorted; non-finite floats and non-data values error)
- Functional: `map(array, fn)`, `filter(array, fn)`,
  `reduce(array, init, fn)`, `sort_by(array, keyfn)` (stable),
  `group_by(array, fn)` → record of key-display → array,
  `any/all(array[, fn])`, `find(array, fn)` → item or `null`,
  `find_index(array, fn)` → index or -1,
  `count(array, fnOrValue)` (function → predicate count, else
  deep-equality count)
- Collections: `push/append(array, v)`, `insert(array, i, v)`,
  `remove_at(array, i)`, `remove(array, v)` (first deep-equal match),
  `first/last(array|string)`, `take/drop(array|string, n)`,
  `chunk(array, size)`, `flatten(array)` (recursive),
  `unique(array)` (deep-equal dedup, order preserved),
  `zip(a, b)`, `enumerate(array|string)`, `sum/product(array)`
  (int-preserving with overflow-to-float), `sort/sorted(array)`,
  `reverse(string|array)`, `min/max(array)` (single-array form),
  `len(string|array|record)`
- Records: `merge(rec, ...)` (shallow, later wins),
  `get(rec|array, key[, default])`, `pick(rec, keys)`, `omit(rec, keys)`,
  `entries(rec)` → `[[k, v], ...]`, `from_entries(pairs)`,
  `invert(rec)` (values become display-form keys)
- Format/parse/convert: `format(fmt, ...)` / `fmt(...)` printf-style
  (`%s %d %i %f %x %X %%`, `-`/`0` flags, width, `.precision`),
  `parse_int(s[, radix])`, `parse_float(s)`, `int(x)`, `float(x)`,
  `bool(x)` (truthiness)
- More math: `log(x[, base])`, `exp(x)`, `atan2(y, x)`, `hypot(a, b)`,
  `clamp(x, lo, hi)`, `sign(x)`
- Predicates: `is_null/is_bool/is_int/is_float/is_number/is_string/
  is_array/is_record/is_function(x)`, `is_nan(x)`, `is_finite(x)`,
  `char(code)` → single-character string
- Strings extra: `pad_start/pad_end(s, len[, pad])`,
  `trim_start/trim_end(s)`, `capitalize(s)`, `title_case(s)`,
  `lines/split_lines(s)`, `words(s)`, `slice(array, start, len)`
  (string form already listed)
- Encoding: `hex_encode(s)`, `hex_decode(s)`, `base64_encode(s)`,
  `base64_decode(s)`, `url_encode(s)`, `url_decode(s)` (`+` = space)
- Misc: `throw(msg)` / `error(msg)` / `fail(msg)` — raise a catchable
  runtime error; `hash(value)` — stable FNV-1a (signed 64-bit);
  `now_ms()` — unix epoch milliseconds
- Random (deterministic): `seed_random(n)`, `random()` → float in
  [0, 1), `random_int(n)` / `random_int(lo, hi)` (inclusive),
  `random_choice(array|string)`. One xorshift64* stream per
  interpreter: same seed + same calls = same sequence
- Records/strings: `keys(record)`, `values(record)`, `has(record, key)`,
  `slice(s, start, len)`, `repeat(s, n)`, `reverse(s)`,
  `starts_with(s, sub)`, `ends_with(s, sub)`, `range(n)` → `[0..n)`,
  `str(x)`, `code_at(s, i)`, `index_of(s, sub)`

## Indexing

`array[int]`, `string[int]` (single-character string), and
`record[string]`. Out-of-bounds and wrong-type indexing are errors.
`slice` (above) is the clamping alternative for arrays/strings.

## Resource limits (always enforced)

- **Fuel**: default 1,000,000 steps per evaluation; every statement and
  expression node spends 1. Exhaustion is an error, never a hang.
- **Call depth**: default 1000 nested function calls. Exceeding it is an
  error, never a stack overflow (evaluation runs on a big-stack worker
  thread; see `eval_source`).
- **Wall clock**: `eval_source` additionally enforces a 30 s deadline,
  checked every 1024 steps; expiry is an error, never a hang. Library
  users can set their own via `Interpreter::with_timeout(secs)`; the
  clock resets per `eval_program` run.

## Errors

Parse errors carry `(line:col)` spans. Runtime errors carry
statement-level `(line:col)` spans (the failing statement's start) and
are annotated with the innermost named call frame
(`in fib(): division by zero (line 3:5)`). The
interpreter never panics on user
input (verified by a 300-case parser fuzz; see `tools/fuzz_check.py`).

## Graphics & meshes (core builtins, host-independent)

- `canvas(w, h)` → CANVAS (1..8192 per side, ≤16.7M px, dark fill);
  `fill(c, color)`, `px(c, x, y, color)`, `px_get(c, x, y)` → `[r,g,b,a]`
  (out-of-bounds reads `[0,0,0,0]`; writes clip silently)
- `line(c, x0, y0, x1, y1, color)`, `rect`/`rect_fill(c, x, y, w, h, color)`,
  `circle`/`circle_fill(c, cx, cy, r, color)`,
  `ellipse`/`ellipse_fill(c, cx, cy, rx, ry, color)`,
  `polygon`/`polygon_fill(c, points, color)` where points are `[x,y]`
  arrays or `{x, y}` records. All draw calls return the canvas.
- Colors: `[r,g,b]`, `[r,g,b,a]`, packed `0xRRGGBB` int, or
  `{r, g, b[, a]}` record; components clamp 0–255.
- `save_png(c, path)` — PNG written by a zero-dependency encoder
  (stored DEFLATE blocks; parent directories created).
  `save_text(path, content)` for SVG/OBJ/text output.
- Meshes: `mesh_cube(size)`, `mesh_sphere(r, seg)`,
  `mesh_cylinder(r, h, seg)`, `mesh_cone(r, h, seg)` → MESH;
  `mesh_translate(m, x, y, z)`, `mesh_rotate(m, "x"|"y"|"z", deg)`,
  `mesh_scale(m, s)` / `(m, x, y, z)`, `mesh_merge(a, b)` return new
  meshes; `save_obj(m, path)` (text), `save_stl(m, path)` (binary,
  normals computed from winding).
- Math: `sin cos tan sqrt pow` → FLOAT; `floor ceil round` → INTEGER.

- `draw_text(c, x, y, text, color, scale)` — built-in 5x7 bitmap font
  (ASCII 32–126; unknown glyphs render `?`), scale = pixel multiplier
- Gradients: `gradient_rect(c, x, y, w, h, top, bottom)` (vertical) and
  `gradient_circle_fill(c, cx, cy, r, center, edge)` (radial). All draw
  ops alpha-blend when the source color's alpha is < 255 ("over"
  compositing); opaque colors replace pixels exactly.
- Mesh UVs/materials/skin: constructors emit per-vertex UVs (cube is
  24 verts, per-face UVs); `mesh_material(m, name, color)` → index
  (materials list is shared across mesh clones, so the index is valid
  immediately); `mesh_assign(m, index)` applies it to all faces;
  `save_obj` writes `vt` lines and a sibling `.mtl` with `usemtl`
  groups when materials exist. `mesh_skin(m, weights, transforms)`
  applies linear-blend skinning: weights are per-vertex
  `[bone, w, bone, w]`, transforms are flat 12-number row-major 3x4
  matrices; returns a new mesh preserving UVs/materials.

## Host API (injected by the Photon daemon)

Member access on namespaces (`photon.sessions.create(...)`) resolves to
host functions. Outside a daemon none are available (clean error).
Core-provided anywhere: `photon.log(...)` (tagged host output),
`photon.time()` (unix seconds). Daemon-provided:

- `photon.providers()` → array of provider id strings
- `photon.sessions.list()` → array of `"id|provider|state"` strings
- `photon.sessions.create(provider, cwd)` → new session id string
- `photon.sessions.prompt(id, text)` → `true` once the turn is running
- `photon.sessions.state(id)` → state string
- `photon.sessions.events(id)` → array of `"kind: content"` strings
- `photon.sleep(ms)` → sleeps, clamped to 0–5000 ms
- `photon.sqlite.query(path, sql)` → array of records (read-only
  connection, row-capped at 2000; writes impossible at SQLite level)
- `photon.neon.payload()` → request-body string for app/workflow runs
  (`null` when absent); apps read their parameters here
- `photon.browser.search(query)` → array of `{title, url, snippet,
  source}` records (Brave API when `PHOTON_BRAVE_API_KEY` or
  `data/brave.key` is configured, else Mojeek/Bing/DuckDuckGo)
- `photon.browser.fetch(url)` / `photon.browser.read(url)` → cleaned
  page text (tags/scripts stripped, capped); `photon.browser.links(url)`
  → array of `{title: link text, url, ...}` records. SSRF-guarded:
  private/loopback/CGNAT/doc-range addresses rejected (pinned-IP
  connect, per-redirect re-validation; `PHOTON_BROWSER_ALLOW_PRIVATE=1`
  opts out)
- `photon.browser.render(url)` → `{title, url, text, links}` from a
  live WebKitGTK render (real JS execution, transient helper process);
  `photon.browser.screenshot(url)` → base64 PNG string
- `photon.openbot.paths()` → `{db, configDir, homeDir, schemaVersion}`
  for the OpenBot port (env `PHOTON_OPENBOT_DB/_CONFIG/_HOME` overrides)

Hosted apps receive an **app-scoped token** in place of the master
token (`__PHOTON_TOKEN__` injection): derived per app, accepted only
for that app's `run`/`attachment`/`events/stream` endpoints — never
for `/api/eval` or the generic host surface.

Scripts are untrusted input: host calls are capability-scoped to the
list above, concurrency-capped by the daemon, and always subject to
fuel limits.

## Explicitly out of scope

Classes/inheritance, coroutines/async, generics, a package registry
(module resolution is file paths via `import`), bytecode compilation
(the tree-walking interpreter is the implementation; per-expression
error spans are therefore statement-level, see Errors).
