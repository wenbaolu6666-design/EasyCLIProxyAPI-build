// Full desktop verification against the actual packaged GUI. CI only, never a developer profile.
const assert = require('node:assert/strict');
const path = require('node:path');
const fs = require('node:fs');
const { spawn, execFileSync } = require('node:child_process');
const { setTimeout: delay } = require('node:timers/promises');
const { createHash } = require('node:crypto');
if (process.env.GITHUB_ACTIONS !== 'true' || process.platform !== 'win32') throw new Error('Only run on a clean GitHub Windows runner');
const { chromium } = require(process.env.PLAYWRIGHT_MODULE);
const exe = path.resolve(process.env.DESKTOP_BINARY);
const app = path.dirname(exe);
const output = path.resolve('desktop-results');
const home = fs.mkdtempSync(path.join(process.env.RUNNER_TEMP, 'ecpa-home-'));
const version = JSON.parse(fs.readFileSync(path.join(app, 'portable-app.json'))).version;
assert.match(version, /^0\.3\.159-test\.mcp-skills\.\d+$/);
assert.equal(version, process.env.EXPECT_VERSION);
assert.ok(!fs.existsSync(path.join(app, 'mcp-servers.json')));
fs.mkdirSync(output, { recursive: true });
const report = { version, sourceRun: process.env.BUILD_RUN, sha256:createHash('sha256').update(fs.readFileSync(exe)).digest('hex'), checks: [] };
const pass = (name, detail) => { report.checks.push({ name, detail }); console.log('PASS', name, detail ?? ''); };
const write = (file, content) => {
  fs.mkdirSync(path.dirname(file), { recursive: true });
  fs.writeFileSync(file, typeof content === 'string' ? content : JSON.stringify(content, null, 2));
};
const read = file => fs.readFileSync(file, 'utf8');
const json = file => JSON.parse(read(file));
const codex = path.join(home,'.codex','config.toml');
const agy = path.join(home,'.gemini','config','mcp_config.json');
const agySettings = path.join(home,'.gemini','antigravity-cli','settings.json');
const zcode = path.join(home,'Documents','.zcode','cli','config.json');
const center = path.join(app,'mcp-servers.json');
const records = () => json(center);
const agentCommands = () => json(agy).mcpServers;
const skillRoot = path.join(home,'.agents','skills');
const zRoot = path.join(home,'Documents','.zcode','skills');
const demoFile = path.join(skillRoot,'sync-demo','SKILL.md');
const copy = path.join(zRoot,'sync-demo','SKILL.md');
const original = '[mcp_servers.documents]\ncommand = "docs-demo"\nargs = ["stage-one"]\nstartup_timeout_sec = 15\n\n[mcp_servers.remote]\nurl = "https://example.test/mcp"\nhttp_headers = { "X-Example" = "fixture" }\n';
write(path.join(app,'config.toml'), 'locale = "zh-CN"\nstart-core-on-launch = false\nsilent-start = false\nwindow-width = 1360\nwindow-height = 900\n[auto-update]\nenabled = false\n');
write(codex, original);
write(agy, { mcpServers: { files: { command:'docs-demo', args:['stage-one'], disabledTools:['keep-me'] }, render: {serverUrl:'https://example.test/render',disabled:true} } });
write(agySettings, { theme:'untouched' });
write(path.join(home,'.zcode/v2/setting.json'),{dataBaseDir:path.join(home,'Documents')});
write(zcode, { mcp:{servers:{chart:{type:'stdio', command:'chart-demo', args:[], enabled:true, timeout:30}}}, ui:{keep:true} });
write(path.join(home,'.openclaw/openclaw.json'),{mcp:{servers:{stale:{command:'stale'}}}});
write(demoFile, '---\nname: Sync demo\ndescription: A shared skill for testing agent synchronization.\n---\n# Shared skill\n\nOriginal text\n');
write(path.join(skillRoot,'sync-demo','helpers','_queue','pending.json'),{keep:true});
for (let i=0; i<280; i++) write(path.join(skillRoot,'shared-'+i,'SKILL.md'), '# Shared '+i+'\n');
for (let i=0; i<240; i++) write(path.join(zRoot,'local-'+i,'SKILL.md'), '# Local '+i+'\n');
for (const dir of [path.join(home,'.codex/skills'),path.join(home,'.gemini/config/skills')]) fs.symlinkSync(skillRoot,dir,'junction');
const fixtureOptions = { executableOverrides:{codex:process.execPath, 'antigravity-cli':process.execPath, zcode:process.execPath} };
const agentBefore = [codex,agy,zcode,agySettings].map(read);
const port = Number(process.env.WEBVIEW_DEBUG_PORT || 19372);
if (!Number.isInteger(port) || port < 1024 || port > 65535) throw new Error('Invalid WebView2 debug port');
const child = spawn(exe, [], { cwd:app, windowsHide:true, env:{...process.env, HOME:home,
  CODEX_HOME:path.dirname(codex), WEBVIEW2_USER_DATA_FOLDER:path.join(home,'webview'),
}, stdio:'inherit' });
let browser, page;
async function until(fn, label, timeout = 45000) {
  const stop = Date.now()+timeout;
  while (Date.now()<stop) {
    if (child.exitCode != null) throw new Error('GUI exited with '+child.exitCode+' waiting for '+label);
    if (await fn()) return;
    await delay(150);
  }
  console.error('WebView status:', child.pid, child.exitCode,child.signalCode, fs.readdirSync(app),fs.existsSync(path.join(home,'webview')));
  try {
    const status = execFileSync('pwsh.exe',['-NoProfile','-Command',
      "if ($PSVersionTable.PSVersion.Major -ne 7) { throw 'PowerShell 7 required' }; Get-Process -Name EasyCLIProxyAPI,msedgewebview2 -ErrorAction SilentlyContinue | Select-Object -First 12 Id,ProcessName,SessionId,MainWindowTitle,Responding |Format-Table -AutoSize; Get-CimInstance Win32_Process -Filter \"Name='msedgewebview2.exe'\" | Where-Object { $_.CommandLine -match 'remote-debugging-port' } | Select-Object ProcessId,ParentProcessId; Get-NetTCPConnection -State Listen -LocalPort 19372 -ErrorAction SilentlyContinue | Select-Object LocalAddress,OwningProcess; exit 0"
    ],{encoding:'utf8',windowsHide:true});
    console.error(status);
  } catch(error) { console.error(error.message); }
  throw new Error('Timed out waiting for '+label);
}
const rpc = (command,args={}) => page.evaluate(({command,args}) => window.__TAURI_INTERNALS__.invoke(command,args), {command,args:{...args,options:fixtureOptions}});
const snap = async name => {
  const cdp = await page.context().newCDPSession(page);
  const {data} = await cdp.send('Page.captureScreenshot', { format:'png', fromSurface:true });
  fs.writeFileSync(path.join(output,name+'.png'),Buffer.from(data,'base64'));
  await cdp.detach();
};
const idle = async () => {
  await page.locator('.mcp-skills-page[aria-busy="false"]').waitFor();
  await page.locator('.mcp-skeleton-list,.mcp-detail-skeleton,.mcp-skeleton-card').first().waitFor({state:'hidden'});
};
const runSync = async () => {
  const start = Date.now();
  await page.locator('.mcp-header-actions > button, .skills-toolbar-right > button').first().click();
  await idle();
  const info = await page.locator('.mcp-action-notice-wrap').first().innerText();
  console.log('Sync finished after',Date.now()-start,'ms:',info.slice(0,190));
  assert.equal(await page.locator('.mcp-sync-errors,.mcp-action-notice-wrap .notice-error').count(),0,info);
  return Date.now()-start;
};
const selectServer = async name => {
  await page.locator('.mcp-server-row-select').filter({has:page.locator('.mcp-server-name',{hasText:new RegExp('^'+name+'$')})}).first().click();
  await page.locator('.mcp-detail-title-row h2',{hasText:name}).waitFor();
};
const toggle = async (where, name) => {
  const input = page.locator(where).getByRole('switch',{name,exact:true});
  const before = await input.isChecked();
  await input.click();
  await idle();
  await until(async()=>await input.isChecked()!==before,'switch '+name,7000);
};
async function main() {
  await until(async()=>{try {return (await fetch('http://127.0.0.1:'+port+'/json/version',{signal:AbortSignal.timeout(1400)})).ok;}catch{return false;}},'WebView2 debugging',60000);
  browser = await chromium.connectOverCDP('http://127.0.0.1:'+port);
  await until(async()=>{page=browser.contexts().flatMap(c=>c.pages()).find(p=>/tauri\.localhost|tauri:/.test(p.url())); return !!page;},'desktop webview');
  page.setDefaultTimeout(22000);
  page.on('pageerror', e=>console.error('WebView error',e.message));
  const nav = async () => {
    await page.waitForSelector('.app-shell',{state:'attached'});
    await page.evaluate(overrides=>{
      localStorage.setItem('cpa-gui.agent-executable-paths.v1',JSON.stringify(overrides));
      localStorage.setItem('easy-cli-proxy-api.locale','zh-CN');
      window.dispatchEvent(new CustomEvent('app:navigate',{detail:'mcp-skills'}));
    },fixtureOptions.executableOverrides);
    await page.locator('.mcp-skills-page').waitFor();
    await idle();
  };
  await nav();
  const ids=(await rpc('list_agent_tool_clients_command')).map(c=>c.id).sort();
  assert.deepEqual(ids,['antigravity-cli','codex','zcode']);
  pass('detected installed targets, ignored leftover OpenClaw settings',ids);
  assert.ok(!fs.existsSync(center));
  assert.deepEqual([codex,agy,zcode,agySettings].map(read),agentBefore);
  pass('opening page is read-only');
  const time = await runSync();
  assert.equal(records().length,4);
  assert.deepEqual([codex,agy,zcode,agySettings].map(read),agentBefore);
  const docs = records().find(s=>s.name==='documents');
  assert.equal(docs.clientNames['antigravity-cli'],'files');
  assert.equal(records().find(s=>s.name==='render').clients['antigravity-cli'],false);
  const skills = await rpc('list_skills');
  assert.equal(skills.length,521);
  assert.deepEqual(skills.find(s=>s.name==='Sync demo').clients,{'antigravity-cli':true,codex:true});
  pass('first sync imports without rewriting clients, merges aliases, includes 521 skills across junctions', {ms:time});
  const stable = [center,codex,agy,zcode,path.join(app,'agent-tool-sync.json')].map(read);
  await runSync();
  assert.deepEqual([center,codex,agy,zcode,path.join(app,'agent-tool-sync.json')].map(read),stable);
  pass('second sync is idempotent');
  await selectServer('documents');
  await snap('01-mcp');
  await toggle('.mcp-detail-panel','Antigravity CLI');
  assert.equal(agentCommands().files.disabled,true);
  assert.equal(read(codex),original);
  assert.deepEqual(agentCommands().files.disabledTools,['keep-me']);
  await toggle('.mcp-detail-panel','Antigravity CLI');
  assert.equal(agentCommands().files.disabled,false);
  pass('individual target on/off preserves native keys and other clients');
  write(codex,original.replace('stage-one','stage-two'));
  await runSync();
  assert.equal(records().find(s=>s.name==='documents').args[0],'stage-two');
  assert.deepEqual(agentCommands().files.args,['stage-two']);
  assert.equal(agentCommands().documents,undefined);
  pass('external edit flows through ECPA to the other local alias');
  await selectServer('documents');
  await page.locator('.mcp-detail-actions button').first().click();
  await page.locator('#mcp-field-args').fill('from-center');
  await page.locator('.mcp-form-dialog .config-dialog-actions .primary-button').click();
  await page.locator('.mcp-form-dialog').waitFor({state:'hidden'});
  assert.match(read(codex),/from-center/);
  assert.match(read(codex),/startup_timeout_sec = 15/);
  assert.deepEqual(agentCommands().files.args,['from-center']);
  pass('editing the existing form pushes to linked clients, keeps client timeouts');
  const local = json(agy);
  local.mcpServers.files.args=['agent-wins'];
  write(agy,local);
  const changes=records();
  changes.find(s=>s.name==='documents').args=['center-wins'];
  write(center,changes);
  await runSync();
  assert.equal(await page.locator('.mcp-conflict-list .mcp-conflict-strip').count(),1);
  assert.deepEqual(agentCommands().files.args,['agent-wins']);
  assert.deepEqual(records().find(s=>s.name==='documents').args,['center-wins']);
  await snap('02-conflict');
  if (!version.endsWith('.1')) {
    local.mcpServers.files.args=['newer-agent-edit'];
    write(agy, local);
    await page.locator('.mcp-conflict-list button').last().click();
    await page.locator('.mcp-action-notice-wrap .notice-error').waitFor();
    await idle();
    assert.deepEqual(agentCommands().files.args,['newer-agent-edit']);
    assert.deepEqual(records().find(s=>s.name==='documents').args,['center-wins']);
    pass('stale UI conflict action refuses to overwrite a third edit');
    local.mcpServers.files.args=['agent-wins'];
    write(agy, local);
    await runSync();
  }
  await page.locator('.mcp-conflict-list button').first().click();
  await idle();
  assert.deepEqual(records().find(s=>s.name==='documents').args,['agent-wins']);
  await runSync();
  assert.match(read(codex),/agent-wins/);
  pass('two-sided edits retained, explicit agent choice resolves conflict and propagates');
  await page.locator('.mcp-sidebar-top .primary-button').click();
  await page.locator('#mcp-field-name').fill('test-added');
  await page.locator('#mcp-field-command').fill('example-tool');
  await page.locator('.mcp-form-dialog').getByRole('switch',{name:'ZCode',exact:true}).click();
  await snap('03-create');
  await page.locator('.mcp-form-dialog .config-dialog-actions .primary-button').click();
  await page.locator('.mcp-form-dialog').waitFor({state:'hidden'});
  assert.equal(json(zcode).mcp.servers['test-added'].command,'example-tool');
  assert.ok(!read(codex).includes('test-added'));
  await selectServer('test-added');
  await page.locator('.mcp-detail-actions button').nth(1).click();
  assert.equal(await page.locator('.mcp-form-dialog .mcp-agent-toggle input:checked').count(),0);
  await page.locator('.mcp-form-dialog .config-dialog-actions .secondary-button').click();
  await page.locator('.mcp-detail-actions button').last().click();
  await page.locator('.mcp-delete-confirm-actions .danger-button').click();
  await idle();
  assert.ok(!json(zcode).mcp.servers['test-added']);
  assert.equal(json(zcode).ui.keep,true);
  assert.ok(!records().some(x=>x.name==='test-added'));
  pass('new, duplicate and confirmed deletion affect the selected target only');
  await page.locator('.mcp-header-actions > button').nth(1).click();
  await page.locator('.mcp-form-dialog textarea').fill(JSON.stringify({mcpServers:{imported:{url:'https://example.test/imported',enabled:false}}}));
  await page.locator('.mcp-form-dialog .config-dialog-actions .primary-button').click();
  await page.locator('.mcp-import-summary-card').waitFor();
  await page.locator('.mcp-form-dialog .config-dialog-actions .secondary-button').click();
  await idle();
  const exported=JSON.parse(await rpc('export_mcp_servers_json'));
  assert.equal(exported.mcpServers.imported.enabled,false);
  assert.equal(exported.mcpServers.imported.type,'http');
  pass('JSON import/export retains disabled HTTP service');
  // Validate protection and recovery when a single agent JSON file becomes invalid.
  const intact = read(zcode);
  write(zcode, '{"mcp":{"servers":42}}');
  await page.locator('.mcp-header-actions > button').first().click();
  await idle();
  await page.locator('.mcp-sync-errors').waitFor();
  assert.equal(read(zcode),'{"mcp":{"servers":42}}');
  assert.equal(records().find(s=>s.name==='chart').clients.zcode,true);
  write(zcode,intact);
  await runSync();
  pass('malformed client is isolated, reported and recoverable without data loss');
  await page.locator('#mcp-subpage-tab-skills').click();
  await page.locator('.skills-toolbar input[type=search]').fill('Sync demo');
  await page.locator('.skill-card-select').first().click();
  await page.locator('.skill-detail-panel .mcp-markdown-prose').waitFor();
  await page.waitForFunction(() => {
    const panel = document.querySelector('.skill-detail-panel');
    if (!panel) return false;
    const rect = panel.getBoundingClientRect();
    return rect.width > 0 && rect.left >= -1 && rect.right <= window.innerWidth + 1;
  });
  await snap('04-skills');
  await page.locator('.skill-detail-panel').getByRole('switch',{name:'Antigravity CLI',exact:true}).click();
  await idle();
  await page.locator('.mcp-action-notice-wrap .notice-error').waitFor();
  assert.ok(fs.existsSync(demoFile));
  assert.equal(await page.locator('.skill-detail-panel').getByRole('switch',{name:'Antigravity CLI',exact:true}).isChecked(),true);
  pass('a shared original cannot be removed by a client without a native skill switch');
  await toggle('.skill-detail-panel','Codex');
  assert.match(read(codex),/enabled = false/);
  assert.ok(fs.existsSync(demoFile));
  await toggle('.skill-detail-panel','Codex');
  await toggle('.skill-detail-panel','ZCode');
  assert.ok(fs.existsSync(copy));
  assert.ok(!fs.existsSync(path.join(zRoot,'sync-demo','helpers','_queue')));
  await page.locator('.skill-detail-header-controls button').click();
  write(copy,'# Agent updated this skill\n');
  await runSync();
  assert.equal(read(demoFile),'# Agent updated this skill\n');
  assert.equal(json(path.join(skillRoot,'sync-demo','helpers','_queue','pending.json')).keep,true);
  assert.ok(!fs.existsSync(path.join(skillRoot,'sync-demo','.ecpa-managed')));
  pass('native skill toggle, managed copy, reverse sync and runtime preservation');
  assert.equal(read(agySettings),agentBefore[3]);
  const cdp = await page.context().newCDPSession(page);
  await cdp.send('Emulation.setDeviceMetricsOverride',{width:760,height:820,deviceScaleFactor:1,mobile:false});
  await page.locator('#mcp-subpage-tab-servers').click();
  await selectServer('documents');
  await snap('05-narrow');
  for (const selector of ['.mcp-skills-page','.mcp-servers-container','.mcp-detail-panel','.mcp-agent-targets']) {
    const dimensions = await page.locator(selector).first().evaluate(el=>[el.clientWidth,el.scrollWidth]);
    assert.ok(dimensions[1] <= dimensions[0]+2,selector+' overflowed: '+dimensions);
  }
  await cdp.send('Emulation.clearDeviceMetricsOverride');
  await cdp.detach();
  pass('narrow-window layout at 760 CSS pixels');
  await page.reload({waitUntil:'domcontentloaded'});
  await nav();
  assert.equal((await rpc('list_mcp_servers')).length,5);
  assert.equal(await page.locator('.mcp-server-row-button').count(),5);
  pass('real desktop reload persists the center');
}
main().catch(async error=>{
  console.error(error);
  if (page) {
    console.error('UI diagnostics:', (await page.locator('body').innerText({timeout:2000}).catch(()=>'' )).slice(0,1600));
    await snap('failure').catch(()=>{});
  }
  process.exitCode=1;
}).finally(async()=>{
  write(path.join(output,'report.json'), report);
  if (browser) await browser.close().catch(()=>{});
  if (child.exitCode===null) child.kill();
});
