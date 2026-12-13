# AlloyScript v0 Specification (frozen)

AlloyScript is a small, dynamically-typed scripting language with a
zero-dependency Rust interpreter. This document freezes v0 semantics;
anything not listed here is an error, not a feature.

## Values

- Integers (`i64`): `42`, `-7` (prefix minus)
- Strings: `"text"` with escapes `\n \t \r \\ \"` and `\${` for a literal
  `${`; unknown escapes yield the escaped character literally.
  Interpolation `"hi ${name}!"` evaluates embedded expressions (brace
  depth tracked). Unterminated strings run to EOF.
- Booleans: `true`, `false`
- Floats (`f64`): `1.5`, `2.0`, `1e3`; hex integers `0xRRGGBB` parse as ints.
  Int/float arithmetic promotes to float; comparisons work across both.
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
- `if (cond) { ... } else { ... }` — expression; truthiness: only
  `false` and `null` are falsy
- `while (cond) { ... }` — statement
- `for (name in iterable) { ... }` — statement; iterable is an array
  (elements) or string (characters); the loop variable is (re)bound per
  iteration in the current environment
- `break;` / `continue;` — loop control; outside a loop (or crossing a
  function boundary) they are errors
- `try { ... } catch (e) { ... }` — statement; runtime errors in the try
  block bind `e` (the error message string) in the current environment
  and run the catch block. `return`/`break`/`continue` propagate normally
- `import "path.as";` — statement; parses and evaluates the file in the
  current environment (shared globals, no namespace isolation). Import
  cycles and missing files are errors. Paths resolve against the host
  process working directory
- Operators by precedence (low→high): assignment, pipe `|>` (below),
  `||`, `&&`, `== !=`, `< > <= >=`, `+ -`, `* / %`, ranges `..`/`..=`,
  prefix `! -`, call/index/member. `&&`/`||` short-circuit and return
  booleans. `+` concatenates strings, `==`/`!=` work on integers,
  booleans, strings. Division/modulo by zero is an error
- Pipe: `value |> f(a)` ≡ `f(value, a)`, `value |> f` ≡ `f(value)`;
  chains left-to-right at the lowest precedence above assignment
- Ranges: `1..4` → `[1, 2, 3]`, `1..=3` → `[1, 2, 3]`, descending works
  too (`4..1` → `[4, 3, 2]`); >100001 elements is an error
- Comments: `//` to end of line. Semicolons after statements optional
  where unambiguous.

## Functions

`let add = fn(x, y) { x + y; };` — closures capture their defining
environment by reference; recursion works because the function name is
bound in that same environment. Wrong arity is an error. Calls of
non-functions are errors.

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
- Functional: `map(array, fn)`, `filter(array, fn)`, `reduce(array, init, fn)`
- Records/strings: `keys(record)`, `values(record)`, `has(record, key)`,
  `slice(s, start, len)`, `repeat(s, n)`, `reverse(s)`,
  `starts_with(s, sub)`, `ends_with(s, sub)`, `range(n)` → `[0..n)`,
  `str(x)`, `code_at(s, i)`, `index_of(s, sub)`

## Indexing

`array[int]` and `string[int]` (single-character string). Out-of-bounds
and wrong-type indexing are errors.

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

Scripts are untrusted input: host calls are capability-scoped to the
list above, concurrency-capped by the daemon, and always subject to
fuel limits.

## Explicitly out of scope for v0

Floats, objects/records, modules/imports, string interpolation,
classes, coroutines/async, `break`/`continue`, logical `&&`/`||`
(use nested `if`), edit-distance sugar of any kind.
