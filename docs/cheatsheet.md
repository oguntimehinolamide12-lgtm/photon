# AlloyScript Cheatsheet

One-page reference. Types: integers, floats, strings, booleans, `null`,
arrays, records, functions/closures, canvas/mesh (graphics builtins).
No classes (records + closures instead). See `SPEC.md` for semantics.

## Syntax forms

```alloyscript
let x = 5;                       // declare (required before assignment)
x = 6; x += 1; x++; ++x;         // assign / compound / inc-dec (also a[i], r.f)
let f = fn(a, b = 2, ...rest) => a + b + len(rest);  // defaults, variadic, arrow body
let g = fn(a) { a + 1 };         // block body; last expression = result
let y = if (x < 2) { x } else if (x < 9) { 8 } else { 9 };
let t = x > 1 ? "big" : "small"; // ternary
let z = maybe ?? 7;              // null-coalescing (value-preserving)
while (i < 5) { i += 1; }        // break; continue;
loop { if (done) { break; } }    // infinite loop
for (v in [1, 2, 3]) { total += v; }
for (i, v in "ab") { print(i, v); }        // indexed for; records iterate keys, int n = 0..n
let [head, ...tail] = [1, 2, 3];           // destructuring (+ assignment form, no let)
let {x, y: z, ...rest} = {x: 1, y: 2, w: 3};
match (v) { 1 => "one", n when n > 2 => "big", _ => "other" }
[1, 2, 3][0]                     // 0-based indexing (records: r["key"], r.key)
"hi ${name}!"  `tpl ${x}`  'sq'  // interpolation; three string delimiters
import "file.as";                // shares env;  import "m.as" as mod;  → mod.name()
try { risky(); } catch (e) { print(e); }
0xFF  0b101  0o17  1_000         // int literals
// line comment   /* block comment */
```

Run: `alloyscript run file.as` · REPL: interactive, `let`s persist per session ·
Daemon: `POST /api/eval` (full `photon.*` available there)

## Operator precedence (loosest → tightest)

```
assignment (= += -= *= /= %=)
  < ternary (?:)
  < pipe (|>)
  < null-coalescing (??)
  < || (or)
  < && (and)
  < |  < ^  < &
  < equality (== !=)            // deep structural equality, all types
  < comparison (< <= > >=, in)   // in: array / substring / record key
  < shift (<< >>)
  < additive (+ -)
  < multiplicative (* / %)
  < ranges (.. ..=)
  < power (**)                   // right-associative; -2**2 == -4
  < prefix (! not, -, +, ~)  postfix (++ --)
  < call / index / member  f(...)  a[i]  r.f  r?.f
```

`&&` and `||` **short-circuit** (`false && f()`, `true || f()` never call `f()`).
`??` short-circuits on non-null. Bitwise/shift ops are integer-only.

## Built-ins (highlights — full list in SPEC.md)

| Area | Built-ins |
| --- | --- |
| Core | `print`, `len` (string\|array\|record), `type`, `assert(v[, msg])`, `locals`, `throw(msg)` |
| Strings | `upper lower trim trim_start trim_end capitalize title_case pad_start pad_end contains replace split join slice repeat reverse starts_with ends_with index_of code_at char lines words` |
| Numbers | `abs min max clamp sign floor ceil round sin cos tan atan2 sqrt pow log exp hypot pi() tau()` |
| Convert/parse | `int float bool str parse_int(s[, radix]) parse_float(s)` |
| Format | `format(fmt, ...)` / `fmt` — printf-style (`%s %d %f %x`, width, precision) |
| JSON | `json_parse(s)`, `json_stringify(v)` |
| Arrays | `map filter reduce sort_by group_by any all find find_index count push append insert remove_at remove first last take drop chunk flatten unique zip enumerate sum product sort sorted reverse min max range(n)` |
| Records | `keys values has get merge pick omit entries from_entries invert` |
| Predicates | `is_null is_bool is_int is_float is_number is_string is_array is_record is_function is_nan is_finite` |
| Encoding | `hex_encode hex_decode base64_encode base64_decode url_encode url_decode` |
| Misc | `hash(v)` (stable FNV-1a), `seed_random(n)`, `random()`, `random_int(n\|lo,hi)`, `random_choice(coll)`, `now_ms()` |

## Host API (`photon.*`, inside the Photon daemon)

| Member                             | Meaning                                                        |
| ---------------------------------- | -------------------------------------------------------------- |
| `photon.log(...)`                  | Log parts through the host (available anywhere).              |
| `photon.time()`                    | Unix seconds (available anywhere).                            |
| `photon.providers()`               | Array of provider id strings.                                 |
| `photon.sessions.list()`           | Array of `"id\|provider\|state"` strings.                     |
| `photon.sessions.create(prov, cwd)`| Create session → session id string.                           |
| `photon.sessions.prompt(id, text)` | Start a turn → `true` when running.                           |
| `photon.sessions.state(id)`        | Session state string.                                         |
| `photon.sessions.events(id)`       | Array of `"kind: content"` strings.                           |
| `photon.sleep(ms)`                 | Pause; **clamped to 0–5000 ms**.                              |

Graphics/mesh builtins (`canvas`, `px`, `mesh_*`, `save_png`, …): see `docs/graphics.md`.

## Common idioms

```alloyscript
// Fibonacci (recursion by let-name; watch depth limit)
let fib = fn(n) { if (n < 2) { n } else { fib(n - 1) + fib(n - 2) } };
fib(10);   // 55

// Accumulation (compound assign)
let total = 0;
for (n in [1, 2, 3, 4]) { total += n; }

// Functional pipeline
let xs = range(10) |> filter(fn(x) { x % 2 == 0 }) |> map(fn(x) { x * x });
let total2 = reduce(xs, 0, fn(a, b) { a + b });   // 120

// Destructure + match
let [first, ...rest] = [1, 2, 3];
let label = match (first) { 1 => "one", _ => "many" };

// Join-based building, guarded indexing (&& short-circuits)
join(["a", "b"], "-");                    // a-b
if (len(items) > 0 && items[0] == "go") { print("starting"); }
```

## Limits

| Limit       | Value                          |
| ----------- | ------------------------------ |
| Fuel        | 1,000,000 steps per run/eval — exhaustion stops execution (infinite loops end here) |
| Call depth  | 1000 — max nested calls/recursion |
| Wall clock  | 30 s per `eval_source` run (CLI file runs raise both budgets) |
| `photon.sleep` | clamped to 5000 ms max per call |

## Gotchas

- **`&&` / `||` exist and short-circuit** — use them to guard calls and
  indexing (`len(a) > 0 && a[0] == ...`). Only `false` and `null` are falsy
  (`0` and `""` are truthy!).
- **Assignment requires a prior `let`** in scope (`y = 3;` alone is invalid);
  `let` in the same scope re-declares/shadows.
- **Field assignment creates fields** (`r.new = 1;` works); index assignment
  is bounds-checked (use `push` to grow arrays).
- **Values are cloned on read**: `let b = a; b[0] = 9;` does not change `a`
  (arrays/records). Assignment paths mutate the root variable's copy.
- **`import` shares the global environment** (no isolation) unless aliased
  (`import "m.as" as mod;` → `mod.name`). Imported top-level `let`s land in
  scope — name collisions clash/clobber. Cycles and missing files are errors.
- **Interpolation escape**: `${expr}` inside strings interpolates; `\${`
  yields a literal `${`. Escapes: `\n \t \r \0 \\ \" \xNN \uXXXX \u{...}`.
- **`break`/`continue` only inside loops**, and never across a function
  boundary (that is an error, not a silent escape).
- **Function result = final expression** of the body block — or use
  `return expr;` anywhere, or the `fn(x) => expr` arrow form.
- **Parenthesize conditions**: `if (cond) { ... }`, `while (cond) { ... }`,
  `match (value) { ... }`.
- **`match` is exhaustive-checked at runtime**: no matching arm (and no `_`
  arm) is an error.
- **Random is deterministic**: same `seed_random(n)` + same calls = same
  sequence, every run. Don't use it for secrets — use `hash()`/host APIs.
