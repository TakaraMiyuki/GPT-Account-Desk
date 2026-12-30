import assert from 'node:assert/strict';
import {localAuthState,restoreAuthFilter} from '../src/domain.ts';

for (const observed of [null,{state:'connected'},{state:'reauth'},{state:'unreachable'},{state:'identityMismatch'}]) {
  for (const desktopCurrent of [false,true]) {
    for (const instanceReady of [false,true]) {
      for (const desktopSaved of [false,true]) {
        const row = {observed,desktopSaved,instanceReady,desktopCurrent};
        assert.equal(localAuthState(row), desktopSaved ? 'saved' : instanceReady ? 'instance' : desktopCurrent ? 'current' : 'none');
      }
    }
  }
}
assert.deepEqual(restoreAuthFilter(['connected']), ['saved']);
assert.deepEqual(restoreAuthFilter(['unlinked']), ['none']);
assert.deepEqual(restoreAuthFilter(['current','instance']), ['current','instance']);
assert.deepEqual(restoreAuthFilter([]), []);
assert.equal(restoreAuthFilter(null), null);
assert.equal(restoreAuthFilter(['reauth']), null);
console.log('PASS: 40 combinations and 6 saved-filter cases');
