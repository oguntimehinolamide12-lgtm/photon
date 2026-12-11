// AlloyScript example: assignment, while, for, arrays
// Run: alloyscript run examples/loops.as

let total = 0;
let i = 0;
while (i < 5) {
    total = total + i;
    i = i + 1;
}
print(total);

let doubled = 0;
for (x in [1, 2, 3, 4]) {
    doubled = doubled + x * 2;
}
print(doubled);

let shout = "";
for (c in "photon") {
    shout = shout + c + ".";
}
print(shout);
