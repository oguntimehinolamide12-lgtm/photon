// AlloyScript example: recursion + closures
// Run: alloyscript run examples/fib.as

let fib = fn(x) {
    if (x < 2) {
        x
    } else {
        fib(x - 1) + fib(x - 2)
    }
};

print(fib(20));
