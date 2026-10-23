// Tiny describe/it/assert harness. No dependencies; runs under `gjs -m`.
const suites = [];
let current = null;

export function describe(name, fn) {
    current = {name, tests: []};
    suites.push(current);
    fn();
    current = null;
}

export function it(name, fn) {
    current.tests.push({name, fn});
}

export const assert = {
    ok(v, msg) {
        if (!v) throw new Error(msg ?? `expected truthy, got ${JSON.stringify(v)}`);
    },
    equal(a, b, msg) {
        if (a !== b)
            throw new Error(msg ?? `expected ${JSON.stringify(b)}, got ${JSON.stringify(a)}`);
    },
    deepEqual(a, b, msg) {
        const x = JSON.stringify(a), y = JSON.stringify(b);
        if (x !== y) throw new Error(msg ?? `expected ${y}, got ${x}`);
    },
};

/** Runs every registered test; returns the number of failures. */
export function runAll(log = print) {
    let passed = 0, failed = 0;
    for (const s of suites) {
        for (const t of s.tests) {
            try {
                t.fn();
                passed++;
                log(`ok   ${s.name} > ${t.name}`);
            } catch (e) {
                failed++;
                log(`FAIL ${s.name} > ${t.name}: ${e.message}`);
            }
        }
    }
    log(`${passed} passed, ${failed} failed`);
    return failed;
}
