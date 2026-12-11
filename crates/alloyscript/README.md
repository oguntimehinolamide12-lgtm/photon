# AlloyScript

A small, safe programming language with a zero-dependency Rust
interpreter. Lexer, Pratt parser, tree-walking evaluator — and hard
resource limits (fuel + recursion depth) so untrusted programs error
cleanly instead of hanging or crashing their host.

Full semantics: [SPEC.md](SPEC.md) (frozen v0).

## Try it

```sh
cargo run -p alloyscript-cli -- run examples/fib.as
cargo run -p alloyscript-cli            # REPL (persistent environment)
cargo run -p alloyscript-cli -- check my_program.as
```

```alloyscript
let fib = fn(x) {
    if (x < 2) { x } else { fib(x - 1) + fib(x - 2) }
};
print(fib(20));
```

## As a library

```rust
let (result, printed) = alloyscript::eval_source("40 + 2")?;
assert_eq!(result, "42");
```

Evaluation runs on a dedicated big-stack thread, so deeply recursive
input hits AlloyScript's own limits — never your process stack.
