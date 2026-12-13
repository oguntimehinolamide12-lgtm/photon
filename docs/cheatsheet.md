# AlloyScript Cheatsheet

One-page reference. Types: integers only (no floats), strings, booleans,
arrays, functions. No objects/dicts/classes, no `try`/`catch`, no modules
beyond `import "path";`.

## Syntax forms

```alloyscript
let x = 5;                       // declare (required before assignment)
x = x + 1;                       // assign existing name only
let f = fn(a) { a + 1 };         // function; body block's last expr = result (no return)
let y = if (x < 2) { x } else { 9 };   // if/else as expression (or statement)
while (i < 5) { i = i + 1; }     // break; continue;  (loops only)
for (c in "abc") { s = s + c; }  // for-in: string chars or array elements
for (n in [1, 2, 3]) { total = total + n; }
[1, 2, 3][0]                     // array literal + 0-based indexing
"hi ${name}!"                    // string interpolation: ${expr}
"a" + "b"                        // string concat
"esc:\n \t \\ \""                // escapes: newline, tab, backslash, quote
import "file.as";                // by path; shares the global env (see Gotchas)
true                             // booleans: true / false
```

Run: `alloyscript run file.as` · REPL: interactive, `let`s persist per session ·
Daemon: `POST /api/eval` (full `photon.*` available there)

## Operator precedence (loosest → tightest)

```
assignment (=)
  < || 
  < &&
  < equality (== !=)
  < comparison (< <= > >=)
  < additive (+ -)
  < multiplicative (* / %)
  < prefix (!, unary -)
  < call / index / member  f(...)  a[i]  photon.log
```

`&&` and `||` **short-circuit**: the right operand is not evaluated when the
left decides the result (`false && f()`, `true || f()` never call `f()`).

## Built-ins

| Built-in                 | Signature / meaning                                       |
| ------------------------ | --------------------------------------------------------- |
| `print`                  | `print(value)` — print value                             |
| `len`                    | `len(s \| arr) -> int` — string/array length             |
| `type`                   | `type(value) -> string` — type name                      |
| `upper`                  | `upper(s) -> string`                                     |
| `lower`                  | `lower(s) -> string`                                     |
| `trim`                   | `trim(s) -> string` — strip leading/trailing whitespace  |
| `split`                  | `split(s, sep) -> [string]`                              |
| `join`                   | `join(parts, sep) -> string`                             |
| `contains`               | `contains(s, sub) -> bool` — substring test              |
| `replace`                | `replace(s, old, new) -> string`                         |
| `abs`                    | `abs(n) -> int`                                          |
| `min`                    | `min(a, b) -> int`                                       |
| `max`                    | `max(a, b) -> int`                                       |

## Host API (`photon.*`, inside the Photon daemon)

| Member                             | Meaning                                                        |
| ---------------------------------- | -------------------------------------------------------------- |
| `photon.log(msg)`                  | Log a message through the host.                               |
| `photon.time()`                    | Current time, as supplied by the host.                        |
| `photon.providers`                 | Available providers (host-defined shape).                     |
| `photon.sessions.create(...)`      | Create session → opaque handle (args host-configured).        |
| `photon.sessions.prompt(h, text)`  | Prompt a session → reply.                                     |
| `photon.sessions.state(h)`         | Session state (host-defined shape).                           |
| `photon.sessions.events(h)`        | Session events (host-defined shape).                          |
| `photon.sleep(ms)`                 | Pause `ms` milliseconds; **clamped to ≤ 5000 ms per call**.   |

## Common idioms

```alloyscript
// Fibonacci (recursion by let-name; watch depth limit)
let fib = fn(n) { if (n < 2) { n } else { fib(n - 1) + fib(n - 2) } };
fib(10);   // 55

// Accumulation loop
let total = 0;
for (n in [1, 2, 3, 4]) { total = total + n; }
total;   // 10

// Counted loop
let i = 0; let sum = 0;
while (i < 5) { i = i + 1; sum = sum + i; }
sum;   // 15

// String building (+= style via concat)
let s = "";
for (c in "abc") { s = s + c; }
s;   // abc

// Join-based building, guarded indexing (&& short-circuits)
join(["a", "b"], "-");                    // a-b
if (len(items) > 0 && items[0] == "go") { print("starting"); }
```

## Limits

| Limit       | Value                          |
| ----------- | ------------------------------ |
| Fuel        | 1,000,000 steps per run/eval — exhaustion stops execution (infinite loops end here) |
| Call depth  | 1000 — max nested calls/recursion |
| `photon.sleep` | clamped to 5000 ms max per call |

## Gotchas

- **`&&` / `||` exist and short-circuit** — no crash risk; use them to guard
  calls and indexing (`len(a) > 0 && a[0] == ...`). Right side is skipped
  when the left side already decides the outcome.
- **Interpolation escape**: `${expr}` inside `"..."` interpolates; `\${`
  yields a literal `${`. Escapes `\n \t \r \\ \"` cover the rest.
- **`import` shares the global environment**: no namespace isolation, no
  module object. Imported top-level code runs and its `let`s land in the
  same global scope — name collisions clash/clobber. Import is by path only.
- **`photon.*` is unavailable outside the daemon, except `photon.log` and
  `photon.time`**: `photon.providers`, `photon.sessions.*`, and
  `photon.sleep` require the daemon (`POST /api/eval`); plain
  `alloyscript run file.as` / REPL only get `log`/`time`.
- **Assignment requires a prior `let`** in scope (`y = 3;` alone is invalid).
- **`break`/`continue` only inside loops** — a `break` outside a loop is invalid.
- **No floats, objects, or `try`/`catch`**: integers only; errors and limit
  exhaustion stop the run/eval — there is no recovery syntax.
- **Function result = final expression** of the body block (no trailing `;`
  on it, no `return` keyword); earlier block lines are `;`-terminated statements.
- **Parenthesize conditions**: `if (cond) { ... } else { ... }`,
  `while (cond) { ... }`.
