const {test} = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const crypto = require('node:crypto');
const {createRequire} = require('node:module');
const writerPath = path.resolve(__dirname, '../../../.github/workflows/beta-writer.yml');
const yaml = fs.readFileSync(writerPath, 'utf8').replace(/\r\n/g, '\n');
const script = yaml.split('          script: |\n')[1].split('\n      - id: remote')[0].split('\n').map(line => line.replace(/^            /, '')).join('\n');
const AsyncFunction = Object.getPrototypeOf(async function() {}).constructor;
const execute = new AsyncFunction('require', 'process', 'github', 'context', 'core', 'fetch', script);
const sha256 = data => crypto.createHash('sha256').update(data).digest('hex');

function fixture() {
  const temp = fs.mkdtempSync(path.join(os.tmpdir(), 'sv-writer-'));
  const previous = process.cwd();
  process.chdir(temp);
  fs.mkdirSync('bundle');
  const tag = 'v0.1.0-beta.3';
  const version = tag.slice(1);
  const sha = 'a'.repeat(40);
  const targets = {'aarch64-apple-darwin':'macos-arm64.dmg', 'x86_64-pc-windows-msvc':'windows-x64.zip', 'x86_64-unknown-linux-gnu':'linux-x64.AppImage'};
  const assets = {};
  const put = (name, value) => {
    const data = Buffer.from(typeof value === 'string' ? value : JSON.stringify(value));
    fs.writeFileSync(path.join('bundle', name), data);
    assets[name] = {sha256:sha256(data), size:data.length};
  };
  for (const [target, suffix] of Object.entries(targets)) {
    const name = `SecureVault-${version}-${suffix}`;
    put(name, `synthetic ${target}`);
    put(`${target}.inventory.json`, {schema:1, commit_sha:sha, tag, target, artifact:name, ...assets[name], probe:{version, target, product_line:'r1'}});
  }
  const lineage = Object.fromEntries(Object.keys(targets).map((target,index) => [target,{artifact_id:index+1,job_id:index+101}]));
  const releaseLineage = {commit_sha:sha,version,targets:Object.fromEntries(Object.entries(targets).map(([target,suffix]) => {
    const name = `SecureVault-${version}-${suffix}`;
    return [target,{artifact:name,...assets[name],inventory_sha256:assets[`${target}.inventory.json`].sha256,...lineage[target]}];
  }))};
  const archive = `SecureVault-${version}-source.tar.gz`;
  put(archive, 'synthetic committed source');
  put(`SecureVault-${version}-source-manifest.json`, {schema:1, commit_sha:sha, tag, version, distribution_complete:true, missing_materials:[], material_evidence:[{path:'synthetic-source', sha256:'b'.repeat(64)}], archive:{name:archive, ...assets[archive]},release_lineage:releaseLineage});
  put('SHA256SUMS', Object.entries(assets).map(([name, value]) => `${value.sha256}  ${name}\n`).join(''));
  const receipt = {schema:1, tag, version, commit_sha:sha, run_id:91, run_attempt:2, lineage, assets};
  const writeReceipt = () => fs.writeFileSync('bundle/release-receipt.json', JSON.stringify(receipt));
  writeReceipt();
  const state = {release:null, assets:[], bytes:new Map(), mutations:[], tag:null, apiFailure:null, envFailure:null, badEnvironment:false, badPolicy:false, downloadFailure:false, corruptDownload:false, artifactSha:sha};
  let id = 100;
  const apiError = status => Object.assign(new Error(`HTTP ${status}`), {status});
  const github = {rest:{
    actions:{getArtifact:async () => ({data:{expired:false, name:`beta-bundle-${receipt.run_attempt}`, workflow_run:{id:91, head_sha:state.artifactSha}}})},
    git:{
      getRef:async () => { if (!state.tag) throw apiError(404); return {data:{object:state.tag}}; },
      getTag:async () => ({data:{object:{type:'commit',sha}}}),
      createRef:async () => {state.mutations.push('create-tag'); state.tag={type:'commit',sha};},
    },
    repos:{
      getReleaseByTag:async () => { if(state.apiFailure) throw apiError(state.apiFailure); if(!state.release || state.release.draft) throw apiError(404); return {data:structuredClone(state.release)}; },
      getRelease:async () => ({data:structuredClone(state.release)}),
      listReleases:async () => ({data:state.release?[structuredClone(state.release)]:[]}),
      listReleaseAssets:async () => ({data:state.assets}),
      createRelease:async value => {state.mutations.push('create-draft'); state.release={id:7, tag_name:value.tag_name, target_commitish:value.target_commitish, draft:true, prerelease:true, html_url:'https://example.invalid/release'}; return {data:structuredClone(state.release)};},
      deleteReleaseAsset:async ({asset_id}) => {state.mutations.push('delete-asset'); state.assets=state.assets.filter(a=>a.id!==asset_id);},
      uploadReleaseAsset:async ({name,data}) => {const chunks=[]; for await(const chunk of data) chunks.push(chunk); const bytes=Buffer.concat(chunks); const asset={id:++id,name}; state.bytes.set(asset.id,bytes); state.assets.push(asset); state.mutations.push(`upload:${name}`); return {data:asset};},
      updateRelease:async () => {state.mutations.push('public'); state.release.draft=false;},
    }
  },
  request:async () => {if(state.envFailure) throw apiError(state.envFailure); return {data:{protection_rules:[{type:'required_reviewers',prevent_self_review:!state.badEnvironment,reviewers:state.noReviewer?[]:[{reviewer:{login:'reviewer'}}]}],deployment_branch_policy:{custom_branch_policies:true,protected_branches:false}}};},
  paginate:async endpoint => typeof endpoint==='string' ? [{name:state.badPolicy?'develop':'master',type:'branch'}] : endpoint===github.rest.repos.listReleases ? (await endpoint()).data : structuredClone(state.assets)};
  const context = {repo:{owner:'vocweb',repo:'securevault'}, sha, runId:91, eventName:'push', ref:'refs/heads/master'};
  const env = {OPERATION:'upload',RELEASE_TAG:tag,SOURCE_SHA:sha,BUNDLE_ID:'30',GITHUB_RUN_ATTEMPT:'2',GH_TOKEN:'synthetic-token',RECEIPT_SHA256:''};
  const fetch = async url => {
    if (state.downloadFailure) return new Response('not-found', {status:404});
    const bytes = state.bytes.get(Number(url.split('/').at(-1)));
    return new Response(state.corruptDownload ? Buffer.from('altered') : bytes, {status:200});
  };
  const approve = () => {env.OPERATION='public'; env.RECEIPT_SHA256=sha256(fs.readFileSync('bundle/release-receipt.json'));};
  const cleanup = () => {process.chdir(previous); fs.rmSync(temp,{recursive:true,force:true});};
  const run = async () => {
    fs.rmSync('downloaded',{recursive:true,force:true});
    return execute(createRequire(__filename), {env}, github, context, {info:()=>{},setOutput:()=>{}}, fetch);
  };
  return {run,state,env,context,receipt,writeReceipt,approve,cleanup,assets,put};
}

async function using(callback) {const f=fixture(); try {await callback(f);} finally {f.cleanup();}}

test('master new version creates draft then publishes exact approved assets', () => using(async f => {
  await f.run();
  assert.equal(f.state.release.draft,true);
  assert.equal(f.state.assets.length,10);
  assert.ok(!f.state.mutations.includes('public'));
  for (const asset of f.state.assets) assert.deepEqual(fs.readFileSync(path.join('downloaded',asset.name)),f.state.bytes.get(asset.id));
  f.approve();
  await f.run();
  assert.equal(f.state.release.draft,false);
  assert.equal(f.state.tag.sha,f.context.sha);
  assert.ok(f.state.mutations.includes('public'));
}));

test('matching public release is a no-op with another valid receipt attempt', () => using(async f => {
  await f.run(); f.approve(); await f.run();
  const mutations=f.state.mutations.length;
  f.receipt.run_attempt=1; f.writeReceipt();
  await f.run();
  assert.equal(f.state.mutations.length,mutations);
}));

test('draft and tag collisions block before any upload', async () => {
  for (const collision of ['draft','tag']) await using(async f => {
    if(collision==='tag') f.state.tag={type:'commit',sha:'b'.repeat(40)};
    else f.state.release={id:7,tag_name:f.env.RELEASE_TAG,target_commitish:'b'.repeat(40),draft:true,prerelease:true};
    await assert.rejects(f.run(), /another commit|identity mismatch/);
    assert.deepEqual(f.state.mutations,[]);
  });
});

test('403, server and network errors never mean absent release', async () => {
  for (const status of [403,500,'network']) await using(async f => {
    f.state.apiFailure=status;
    await assert.rejects(f.run(),new RegExp(`HTTP ${status}`));
    assert.deepEqual(f.state.mutations,[]);
  });
});

test('dispatch, tag, develop, and unapproved digest cannot publish', async () => {
  for (const mode of ['dispatch','tag','develop','digest']) await using(async f => {
    await f.run(); f.state.mutations=[]; f.approve();
    if(mode==='dispatch') f.context.eventName='workflow_dispatch';
    if(mode==='tag') f.context.ref='refs/tags/'+f.env.RELEASE_TAG;
    if(mode==='develop') f.context.ref='refs/heads/develop';
    if(mode==='digest') f.env.RECEIPT_SHA256='0'.repeat(64);
    await assert.rejects(f.run(), /approval/);
    assert.deepEqual(f.state.mutations,[]);
  });
});

test('missing environment, reviewer policy or self-review protection holds draft', async () => {
  for (const mode of ['404','403','self','branch','reviewer']) await using(async f => {
    await f.run(); f.approve(); f.state.mutations=[];
    if(mode==='404'||mode==='403') f.state.envFailure=Number(mode);
    if(mode==='self') f.state.badEnvironment=true;
    if(mode==='branch') f.state.badPolicy=true;
    if(mode==='reviewer') f.state.noReviewer=true;
    await assert.rejects(f.run(),/HTTP|approval|branch/);
    assert.deepEqual(f.state.mutations,[]);
  });
});

test('mutated, missing or extra draft assets and changed tag cannot publish', async () => {
  for (const mode of ['missing','extra','changed','tag','unreadable']) await using(async f => {
    await f.run(); f.approve(); f.state.mutations=[];
    if(mode==='missing') f.state.assets.pop();
    if(mode==='extra') f.state.assets.push({id:999,name:'unreviewed'});
    if(mode==='changed') f.state.corruptDownload=true;
    if(mode==='tag') f.state.tag={type:'commit',sha:'b'.repeat(40)};
    if(mode==='unreadable') f.state.downloadFailure=true;
    await assert.rejects(f.run(), /asset set|digest|another commit|verify remote/);
    assert.deepEqual(f.state.mutations,[]);
  });
});

test('missing package/source and altered local receipt block without mutation', async () => {
  for (const mode of ['package','source','bytes','sha','foreign']) await using(async f => {
    if(mode==='package') fs.unlinkSync('bundle/'+Object.keys(f.assets)[0]);
    if(mode==='source') fs.unlinkSync('bundle/SecureVault-0.1.0-beta.3-source.tar.gz');
    if(mode==='bytes') fs.appendFileSync('bundle/'+Object.keys(f.assets)[0],'changed');
    if(mode==='sha') {f.receipt.commit_sha='b'.repeat(40); f.writeReceipt();}
    if(mode==='foreign') f.state.artifactSha='b'.repeat(40);
    await assert.rejects(f.run());
    assert.deepEqual(f.state.mutations,[]);
  });
});

test('rerun same immutable bundle is idempotent and rebuilt bytes need new approval', () => using(async f => {
  await f.run();
  f.state.mutations=[];
  await f.run();
  assert.deepEqual(f.state.mutations,[]);
  f.approve();
  const target=Object.keys(f.receipt.lineage)[0];
  const name=Object.keys(f.assets)[0];
  f.put(name, 'rebuilt package');
  const inventory=JSON.parse(fs.readFileSync(`bundle/${target}.inventory.json`));
  Object.assign(inventory,f.assets[name]);
  f.put(`${target}.inventory.json`,inventory);
  const sourceName='SecureVault-0.1.0-beta.3-source-manifest.json';
  const source=JSON.parse(fs.readFileSync('bundle/'+sourceName));
  Object.assign(source.release_lineage.targets[target],f.assets[name],{inventory_sha256:f.assets[`${target}.inventory.json`].sha256});
  f.put(sourceName,source);
  f.put('SHA256SUMS',Object.entries(f.assets).filter(([key])=>key!=='SHA256SUMS').map(([key,value])=>`${value.sha256}  ${key}\n`).join(''));
  f.writeReceipt();
  await assert.rejects(f.run(),/approval/);
  assert.deepEqual(f.state.mutations,[]);
}));

test('incomplete source manifest cannot turn a reviewed draft public', () => using(async f => {
  const name='SecureVault-0.1.0-beta.3-source-manifest.json';
  const source=JSON.parse(fs.readFileSync('bundle/'+name));
  source.distribution_complete=false; source.missing_materials=['runtime source'];
  f.put(name, source); f.writeReceipt();
  await f.run(); f.approve(); f.state.mutations=[];
  await assert.rejects(f.run(), /source materials/);
  assert.deepEqual(f.state.mutations,[]);
}));

test('old source/binary lineage and a tampered public receipt are never accepted', async () => {
  await using(async f => {
    const name='SecureVault-0.1.0-beta.3-source-manifest.json';
    const source=JSON.parse(fs.readFileSync('bundle/'+name));
    source.release_lineage.commit_sha='b'.repeat(40);
    f.put(name,source); f.writeReceipt();
    await assert.rejects(f.run(),/lineage/);
    assert.deepEqual(f.state.mutations,[]);
  });
  await using(async f => {
    await f.run(); f.approve(); await f.run();
    f.state.mutations=[];
    const asset=f.state.assets.find(item=>item.name==='release-receipt.json');
    const receipt=JSON.parse(f.state.bytes.get(asset.id));
    receipt.commit_sha='b'.repeat(40);
    f.state.bytes.set(asset.id,Buffer.from(JSON.stringify(receipt)));
    await assert.rejects(f.run(),/Public receipt/);
    assert.deepEqual(f.state.mutations,[]);
  });
});
