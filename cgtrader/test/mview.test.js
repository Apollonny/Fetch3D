'use strict';

const test = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const { extractTo } = require('../src/mview');

test('extractTo assigns unique filenames when sanitized entries collide', () => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'fetch3d_mview_test_'));
  try {
    const parsed = {
      entries: [
        { name: 'tex/a:b.png', data: Buffer.from('one') },
        { name: 'tex/a_b.png', data: Buffer.from('two') },
        { name: 'TEX/A_B.png', data: Buffer.from('three') },
        { name: '../a_b.png', data: Buffer.from('four') },
        { name: 'a_b.png', data: Buffer.from('five') },
      ],
    };
    const written = extractTo(parsed, dir);
    assert.equal(written.length, 5);
    assert.equal(new Set(written.map((w) => w.toLowerCase())).size, 5);
    const contents = written.map((w) => fs.readFileSync(path.join(dir, w), 'utf8'));
    assert.deepEqual(contents, ['one', 'two', 'three', 'four', 'five']);
  } finally {
    fs.rmSync(dir, { recursive: true, force: true });
  }
});
