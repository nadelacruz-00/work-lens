// Allow-list check for the D-Bus integration test: the bus may hold only the
// bus driver and our own connections. Anything else means it is not the
// private bus the test created, and the test must refuse to export anything.
const BUS_DRIVER = 'org.freedesktop.DBus';

/**
 * @param {string[]} names result of org.freedesktop.DBus.ListNames
 * @param {string[]} ownUniqueNames unique names of the test's own connections
 */
export function isIsolatedBus(names, ownUniqueNames) {
    if (!Array.isArray(names) || !names.includes(BUS_DRIVER))
        return false;
    const allowed = new Set([BUS_DRIVER, ...(ownUniqueNames ?? [])]);
    return names.every(n => allowed.has(n));
}
