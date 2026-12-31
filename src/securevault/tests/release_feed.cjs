const {test} = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const {spawnSync} = require('node:child_process');

const workflow = fs.readFileSync(path.resolve(__dirname, '../../../.github/workflows/publish-beta-updates.yml'), 'utf8').replace(/\r\n/g, '\n');
const step = workflow.split('      - name: Require an already-public download release\n')[1];
const guard = step.split('        run: |\n')[1].split('\n      - ')[0].split('\n').map(line => line.replace(/^          /, '')).join('\n');
const sha = 'a'.repeat(40);
const release = {draft:false, prerelease:true, target_commitish:sha, tag_name:'v0.1.0-beta.4'};

function run(value, status = 0, repository = 'vocweb/securevault') {
  const api = 'gh() { [[ "$1" == api ]] || return 97; printf "%s" "$RELEASE_JSON"; return "$API_STATUS"; }\n';
  const result = spawnSync('bash', ['-c', api + guard], {encoding:'utf8', env:{...process.env, REPOSITORY:repository, TAG:release.tag_name, SOURCE_SHA:sha, RELEASE_JSON:JSON.stringify(value), API_STATUS:String(status)}});
  if (result.error) throw result.error;
  return result;
}

test('feed accepts only the exact already-public prerelease', () => {
  assert.equal(run(release).status, 0);
  for (const patch of [{draft:true}, {prerelease:false}, {target_commitish:'b'.repeat(40)}, {tag_name:'v0.1.0-beta.3'}, {draft:null}]) {
    assert.notEqual(run({...release,...patch}).status, 0, JSON.stringify(patch));
  }
  assert.notEqual(run(release, 0, 'other/repository').status, 0);
});

test('feed fails closed on API errors even if the response body looks valid', () => {
  for (const status of [1,22]) assert.notEqual(run(release,status).status, 0);
});
