# AlloyScript Tutorial

AlloyScript is the small scripting language used for Photon scripts. This
tutorial is written for a human reading it for the first time — and for an AI
model learning the language from this document — so every example uses only
the real, supported syntax described here.

**What the language has**

- Integers, strings, booleans, arrays, and functions
- `let` variables, assignment, `if`/`else`, `while`, `for ... in`
- `&&`, `||`, `!`, comparisons, and integer arithmetic
- String interpolation with `${expr}`
- A small set of built-in functions (listed below)
- Files pulled in with `import "file.as";`
- A `photon.*` host API when a script runs inside the Photon daemon

**What the language does not have** — do not use these, they are not part of
AlloyScript:

- No floating-point numbers (numbers are integers: `5`, not `5.5`)
- No objects, dictionaries, classes, or structs
- No modules or packages beyond `import "path";`
- No `try`/`catch` — there is no error-recovery syntax
- No `break`/`continue` outside a loop
- No assignment to a name that was not first declared with `let`

## 1. Hello, world!

Create a file called `hello.as`:

```alloyscript
print("Hello, world!");
```

Run it:

```sh
alloyscript run hello.as
```

`print(...)` is a built-in function that prints its argument. That is the
whole program: a call, terminated with a semicolon.

You can also try single snippets in the interactive **REPL**. In the REPL,
bindings you create with `let` stay available on later lines of the same
session, which makes it a convenient place to experiment:

```alloyscript
let x = 5;
print(x);
```

## 2. Variables: `let` and assignment

Declare a variable with `let`, then change it with assignment:

```alloyscript
let x = 5;
x = x + 1;
print(x);          // 6
```

Rules to remember:

- A variable must be declared with `let` before it can be assigned.
  `y = 3` on its own is not valid — write `let y = 3;` first.
- The initializer determines the value's type: `let x = 5;` makes an
  integer, `let s = "hi";` makes a string, `let ok = true;` makes a boolean.
- Statements end with `;`.

Numbers are integers (`42`, `0xFF`, `0b101`, `1_000`) or floats
(`2.5`, `1e3`); int/float arithmetic promotes to float. Compound
assignment (`x += 1`, also `r.f[0] += 1`) and `++`/`--` (pre- and
postfix) work on variables, indexes, and record fields.

### Arithmetic and comparison operators

```alloyscript
let a = 2 + 3 * 4;     // 14 — * binds tighter than +
let b = (2 + 3) * 4;   // 20 — parentheses group as usual
let c = 10 - 4;        // 6
let d = 10 % 3;        // 1 — remainder
let e = -a;            // unary minus
let p = 2 ** 10;       // 1024 — power (right-associative: 2 ** 3 ** 2 == 512)
let bits = (12 & 10) | (1 << 4);   // 24 — bitwise &, |, ^, ~, <<, >>
let label = a > 10 ? "big" : "small";      // ternary
let fallback = maybe ?? 7;                 // null-coalescing
```

Comparisons produce booleans:

```alloyscript
1 < 2        // true
3 <= 3       // true
4 > 5        // false
5 >= 5       // true
5 == 5       // true
5 != 6       // true
```

## 3. Strings

Strings are written with double quotes — backticks and single quotes
work identically (`` `text` ``, `'text'`). `+` concatenates two strings:

```alloyscript
let greeting = "Hello";
let msg = greeting + ", world!";
print(msg);          // Hello, world!
```

### Escape sequences

Inside a string, a backslash escapes the next character:

| Escape | Meaning        |
| ------ | -------------- |
| `\n`   | newline        |
| `\t`   | tab            |
| `\r`   | carriage return |
| `\0`   | NUL            |
| `\\`   | a backslash    |
| `\"`   | a double quote |
| `\xNN` | hex byte (e.g. `\x41` = `A`) |
| `\uXXXX`, `\u{...}` | Unicode code point |

```alloyscript
print("line one\nline two");
print("she said \"hi\"");
```

### Interpolation: `${expr}`

`${...}` inside a string evaluates the expression inside the braces and
inserts its text:

```alloyscript
let name = "Ada";
print("hi ${name}!");        // hi Ada!
print("next is ${1 + 2}");   // next is 3
```

The expression inside `${...}` can be as complex as you like — variables,
calls, arithmetic:

```alloyscript
let n = 3;
print("square: ${n * n}");
let word = "abcd";
print("len: ${len(word)}");   // len is a built-in, see section 8
```

Because `${` always starts an interpolation, do not rely on an escape
sequence to produce a literal `${` in text. If you truly need those characters, build them
from separate pieces, e.g. `"$" + "{not interpolated}"`.

### Building a string in a loop

Concatenate piece by piece (a full example is in section 6):

```alloyscript
let s = "";
for (c in "abc") { s = s + c; }
print(s);   // abc
```

## 4. Arrays and indexing

Array literals use square brackets. Indexing is 0-based, and `[]` binds
tightly, so you can index a literal or a call result directly:

```alloyscript
let nums = [1, 2, 3];
print(nums[0]);        // 1
print([1, 2, 3][0]);   // 1
print(len(nums));      // 3
```

Arrays can hold any values, including other arrays:

```alloyscript
let words = ["red", "green", "blue"];
print(words[1]);       // green

let grid = [[1, 2], [3, 4]];
print(grid[1][0]);     // 3
```

Valid indices run from `0` to `len(array) - 1`. Use `len(...)` (section 8)
rather than guessing a size.

## 5. Conditions: `if` / `else` and logical operators

### `if` / `else`

`if` can be used as an expression — it evaluates to the value of the branch
that runs:

```alloyscript
let x = 1;
let y = if (x < 2) { x } else { 9 };
print(y);   // 1
```

As a statement, the same form performs whichever branch applies:

```alloyscript
if (x < 2) {
  print("small");
} else {
  print("big");
}
```

To test several cases, nest an `if` inside the `else` block.

### `&&`, `||`, and `!`

`&&` (and), `||` (or), and `!` (not) work on booleans:

```alloyscript
let a = true && false;   // false
let b = true || false;   // true
let c = !true;           // false
```

Both `&&` and `||` **short-circuit**: the right side is not evaluated when
the left side already decides the result.

```alloyscript
let boom = fn() { print("boom"); false };

false && boom();   // prints nothing — boom() is never called
true || boom();    // prints nothing — boom() is never called

true && boom();    // prints "boom", then false
```

Use this to guard an operation behind a check:

```alloyscript
if (len(items) > 0 && items[0] == "go") {
  print("starting");
}
```

Here `items[0]` is only evaluated when the array is non-empty.

## 6. Loops: `while`, `for ... in`, `break`, `continue`

### `while`

`while (cond) { ... }` repeats while the condition is true:

```alloyscript
let i = 0;
let total = 0;
while (i < 5) {
  i = i + 1;
  total = total + i;
}
print(total);   // 1+2+3+4+5 = 15
```

### `for (value in iterable)`

`for` walks every element of an array, or every character of a string:

```alloyscript
let s = "";
for (c in "abc") { s = s + c; }
print(s);   // abc

let total = 0;
for (n in [10, 20, 30]) { total = total + n; }
print(total);   // 60
```

### `break` and `continue`

- `break` exits the enclosing loop immediately.
- `continue` skips the rest of the current iteration and goes to the next.

Both are only allowed **inside** a loop:

```alloyscript
let i = 0;
while (true) {
  i = i + 1;
  if (i == 3) { continue; }   // skip printing 3
  if (i > 5) { break; }       // stop after 5
  print(i);
}
// prints 1, 2, 4, 5
```

## 7. Functions, closures, and recursion

A function is an `fn` expression: `fn(params) { body }`. Assign it with
`let` and call it with `(...)`:

```alloyscript
let f = fn(a) { a + 1 };
print(f(41));   // 42

let add = fn(a, b) { a + b };
print(add(2, 3));   // 5
```

A function body is a block. The block's value — its final expression, with
no trailing semicolon on that last expression — is the function's result.
Earlier lines in the block are ordinary statements separated by `;`:

```alloyscript
let greet = fn(name) {
  let msg = "Hi ${name}!";
  msg
};
print(greet("Sam"));   // Hi Sam!
```

There is no `return` keyword; the final expression is the result. Function
parameters are bound for the call, like local `let`s.

### Closures

A function captures variables from the scope where it was created:

```alloyscript
let makeAdder = fn(n) { fn(x) { x + n } };
let add5 = makeAdder(5);
let add10 = makeAdder(10);

print(add5(1));    // 6
print(add10(1));   // 11
```

Each `makeAdder(5)` call creates a new `add5` that remembers its own `n`.

### Recursion

A `let`-bound function can call itself by name:

```alloyscript
let fib = fn(n) {
  if (n < 2) { n } else { fib(n - 1) + fib(n - 2) }
};
print(fib(10));   // 55
```

Every recursive call uses one level of the call-depth budget (section 10),
so recursion needs a base case that stops it.

## 8. Built-in functions

These are available everywhere, with no import needed:

| Built-in                    | Meaning                                       |
| --------------------------- | --------------------------------------------- |
| `print(value)`              | Print the value.                              |
| `len(value)`                | Length of a string, array, or record.         |
| `type(value)`               | The type name of the value.                   |
| `upper(s)`                  | Upper-case copy of the string.                |
| `lower(s)`                  | Lower-case copy of the string.                |
| `trim(s)`                   | String with leading/trailing whitespace removed. |
| `split(s, sep)`             | Split a string into an array of strings.      |
| `join(parts, sep)`          | Join an array of strings with `sep` between them. |
| `contains(s, sub)`          | `true` if the string contains the substring.  |
| `replace(s, old, new)`      | String with `old` replaced by `new`.          |
| `abs(n)`                    | Absolute value (int or float).                |
| `min(a, b)` / `min(arr)`    | Smaller of two numbers, or smallest element.  |
| `max(a, b)` / `max(arr)`    | Larger of two numbers, or largest element.    |
| `format(fmt, ...)`          | Printf-style: `%s %d %f %x`, width, precision. |
| `map/filter/reduce`         | Functional array transforms (also `sort_by`, `group_by`, `find`, `any`, `all`, `count`). |
| `sort(arr)`                 | Sorted copy (numbers, strings, nested).       |
| `push(arr, v)`              | New array with `v` appended (`append` alias). |
| `merge(a, b)` / `get(r, k)` | Record merge / safe field access.             |
| `json_parse/json_stringify` | JSON round-trip (records/arrays/scalars).     |
| `parse_int/parse_float`     | Parse strings to numbers (`int/float/bool` convert values). |
| `random()/hash(x)`          | Deterministic RNG (`seed_random(n)` reseeds) and stable FNV-1a hash. |
| `throw(msg)`                | Raise a `try/catch`-able error.               |

The full built-in list (math, strings, encoding, predicates, collections,
records) is in `crates/alloyscript/SPEC.md` and `docs/cheatsheet.md`.

A quick tour:

```alloyscript
print(len("abcd"));                 // 4
print(len([1, 2, 3]));              // 3
print(type(5));                     // the type name for an integer
print(type("hi"));                  // the type name for a string
print(upper(trim("  hi ")));        // HI
print(lower("LOUD"));               // loud
print(split("a,b,c", ","));         // ["a", "b", "c"]
print(join(["a", "b", "c"], "-"));  // a-b-c
print(contains("hello", "ell"));    // true
print(replace("file.txt", ".txt", ".as"));  // file.as
print(abs(-7));                     // 7
print(min(3, 9));                   // 3
print(max(3, 9));                   // 9
```

## 9. Importing another file

`import "file.as";` loads another AlloyScript file by path:

```alloyscript
import "helpers.as";

print(double(21));
```

Important semantics:

- Import is **by path only**. There are no packages, namespaces, or module
  objects — the imported file is not wrapped in anything.
- The import **shares the global environment**. Top-level `let`s from the
  imported file are available afterwards, and imported code runs in the
  same scope as your file. Choose names that will not collide with your own
  globals.
- Because the environment is shared, a name defined in two files is one
  name, not two — imports do not isolate anything.

A typical split: definitions in the imported file, the "main" program in
the importing file.

```alloyscript
// helpers.as
let double = fn(n) { n * 2 };
```

```alloyscript
// main.as
import "helpers.as";
print(double(21));   // 42
```

## 10. Limits: fuel and call depth

Every AlloyScript run/evaluation has two safety budgets:

- **Fuel: 1,000,000** execution steps. When the fuel runs out, execution
  stops with an error instead of running forever. Loops and calls consume
  fuel, so an infinite loop ends at the fuel limit rather than hanging.
- **Call depth: 1000.** Function calls and recursion nest at most 1000 deep.
  A recursive function whose base case is never reached will hit this
  limit and stop.

Practical advice: put a base case in every recursive function, and make
sure every `while (true)` loop has a reachable `break` (or a condition
that eventually becomes false).

## 11. Running scripts, the REPL, and the Photon daemon

### From the command line

```sh
alloyscript run file.as
```

### The REPL

The interactive REPL evaluates lines as you type them and keeps `let`
bindings for the rest of the session. It is the fastest way to check, for
example, what an expression or a built-in does before putting it in a file.

### The `photon.*` host API

Scripts evaluated inside the **Photon daemon** get an extra `photon`
namespace. `photon.*` is host API, not language syntax — there are no
user-defined objects in AlloyScript itself.

| Member                        | What it does                                            |
| ----------------------------- | ------------------------------------------------------- |
| `photon.log(msg)`             | Log a message through the host.                        |
| `photon.time()`               | The current time, as supplied by the host.             |
| `photon.providers`            | The host's available providers (host-defined shape).   |
| `photon.sessions.create(...)` | Create a session; returns an opaque session handle.    |
| `photon.sessions.prompt(handle, text)` | Send a prompt to a session and get its reply. |
| `photon.sessions.state(handle)` | The session's current state (host-defined shape).    |
| `photon.sessions.events(handle)` | The session's events (host-defined shape).          |
| `photon.sleep(ms)`            | Pause for the given milliseconds (see clamp below).    |

A typical daemon-side sketch (provider/model values and result shapes are
supplied by your daemon/host configuration — treat the session handle as
opaque and pass it back unchanged):

```alloyscript
photon.log("starting");
print(photon.time());

let session = photon.sessions.create(provider, model);
let reply = photon.sessions.prompt(session, "Say hello");
print(reply);
print(photon.sessions.state(session));
print(photon.sessions.events(session));

photon.sleep(250);
```

Notes:

- `photon.sleep(ms)` pauses execution, but a single call is **clamped to
  at most 5000 ms**.
- `photon.providers`, `photon.sessions.*`, and `photon.sleep` are only
  available inside the daemon. Outside the daemon (plain
  `alloyscript run file.as`, the REPL), only `photon.log` and
  `photon.time` are available — the rest of `photon.*` will fail there.

### Evaluating through the daemon: `POST /api/eval`

The Photon daemon exposes an HTTP endpoint, `POST /api/eval`, that evaluates
AlloyScript source server-side — this is where the full `photon.*` API
above is available. Schematically:

```text
POST /api/eval HTTP/1.1
Host: <your photon daemon>

print("Hello from the daemon!");
```

Send AlloyScript source as the request body to your daemon's `/api/eval`
endpoint (use your daemon's host/port and accepted payload format) and
read the result or error from the response.

## 12. Quick reference of the whole language

```alloyscript
// variables
let x = 5;
x = x + 1;                       // x must have been let-declared first

// functions (closures, recursion by name; defaults, ...rest, arrow bodies)
let f = fn(a, b = a * 2) => a + b;
let fib = fn(n) { if (n < 2) { n } else { fib(n - 1) + fib(n - 2) } };

// conditionals (usable as expressions) + ternary + match
let y = if (x < 2) { x } else if (x < 9) { 8 } else { 9 };
let t = x > 1 ? "big" : "small";
let m = match (x) { 1 => "one", n when n > 3 => "big", _ => "other" };

// loops + break/continue (loops only)
while (i < 5) { i += 1; }
loop { if (done) { break; } }
for (c in "abc") { s += c; }
for (i, v in [10, 20]) { total += i * v; }

// arrays, records, indexing, destructuring, spread
[1, 2, 3][0]
let [head, ...tail] = [1, 2, 3];
let {field, other: renamed} = {field: 1, other: 2};
let all = [0, ...tail];
r.field = 3;               // field assignment (creates the field if absent)

// strings
"hi ${name}!"                    // interpolation
"a" + "b"                        // concatenation

// logic (short-circuiting)
a && b
a || b
!a

// imports and host API
import "file.as";
photon.log("hi");
```

Operator precedence, from loosest to tightest:
assignment (`=`, `+=`, …) `<` ternary (`?:`) `<` pipe (`|>`) `<` `??`
`<` `||` `<` `&&` `<` `|` `<` `^` `<` `&` `<` equality (`==`, `!=`, deep)
`<` comparison (`<`, `<=`, `>`, `>=`, `in`) `<` shift (`<<`, `>>`)
`<` additive (`+`, `-`) `<` multiplicative (`*`, `/`, `%`) `<` ranges
(`..`, `..=`) `<` power (`**`, right-associative)
`<` prefix (`!`, `-`, `+`, `~`) / postfix (`++`, `--`)
`<` call / index / member (`f(...)`, `a[i]`, `r.f`, `r?.f`, `photon.log`).

Run any file from the command line with `alloyscript run file.as`, try
snippets in the REPL, and use `POST /api/eval` on the Photon daemon when
you need the full `photon.*` host API.
