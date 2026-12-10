const { chromium } = require(process.env.PLAYWRIGHT_MODULE || 'playwright');
const assert = require('node:assert/strict');
const { mkdir } = require('node:fs/promises');
const path = require('node:path');

(async () => {
  const { createServer } = await import('vite');
  const react = (await import('@vitejs/plugin-react')).default;
  const server = await createServer({
    configFile: false, plugins: [react()], logLevel: 'error',
    server: { host: '127.0.0.1', port: 0, watch: null },
  });
  let browser;
  try {
    await server.listen();
    const base = 'http://127.0.0.1:' + server.httpServer.address().port;
    const url = base + '/tests/fixtures/step2api-config/';
    const output = process.env.STEP2API_SCREENSHOTS || 'artifacts/step2api-config';
    await mkdir(output, { recursive: true });
    browser = await chromium.launch({ args: ['--no-proxy-server'] });
    const page = await browser.newPage({ viewport: { width: 1360, height: 900 } });
    await page.addInitScript(() => localStorage.setItem('easy-cli-proxy-api.locale', 'zh-CN'));
    const errors = [];
    page.on('pageerror', err => errors.push(String(err)));
    await page.goto(url);
    const dialog = page.getByRole('dialog');
    const pg = dialog.getByRole('region', { name: 'Playground' });
    const task = dialog.getByRole('region', { name: '新建任务' });
    await pg.waitFor();
    assert.equal(await pg.getByRole('slider').count(), 4);
    assert.equal(await task.getByRole('slider').count(), 0);
    assert.match(await pg.getByText('Studio 默认 0.95。', { exact: false }).textContent(), /候选词/);
    assert.equal(await pg.getByRole('combobox', { name: '联网搜索' }).inputValue(), '');
    assert.match(await pg.getByRole('combobox', { name: '联网搜索' }).locator('option:checked').textContent(), /禁用|关闭|停用/);
    assert.equal(await task.getByRole('combobox', { name: '思考模式' }).inputValue(), 'false');
    const groups = dialog.getByRole('navigation', { name: '配置分组' });
    await groups.getByRole('button', { name: 'Playground' }).click();
    assert.equal(await pg.getByRole('heading').evaluate(node => node === document.activeElement), true);
    await page.screenshot({ path: path.join(output, 'playground.png'), animations: 'disabled' });
    await groups.getByRole('button', { name: '新建任务' }).click();
    assert.equal(await task.getByRole('heading').evaluate(node => node === document.activeElement), true);
    await page.screenshot({ path: path.join(output, 'task.png'), animations: 'disabled' });

    const temperature = pg.getByRole('spinbutton', { name: /随机性/ });
    await temperature.fill('1.1');
    await dialog.getByRole('button', { name: '保存', exact: true }).click();
    assert.match(await pg.getByText('请输入 0 至 1 之间的值。').textContent(), /0 至 1/);
    await temperature.fill('0');
    assert.equal(await pg.getByRole('slider', { name: '随机性' }).inputValue(), '0');
    await pg.getByRole('button', { name: '使用默认值 · 核采样' }).click();
    await task.getByRole('combobox', { name: '思考模式' }).selectOption('');
    await task.getByRole('combobox', { name: '思考强度' }).selectOption('max');
    await dialog.getByRole('button', { name: '保存', exact: true }).click();
    await page.locator('body[data-saved-config]').waitFor();
    const saved = JSON.parse(await page.locator('body').getAttribute('data-saved-config'));
    assert.deepEqual(saved, { playground_temperature: 0, playground_top_p: null, task_thinking: null, task_effort: 'max' });

    await page.setViewportSize({ width: 390, height: 844 });
    await page.goto(url);
    await pg.waitFor();
    const panel = page.locator('.plugin-config-body');
    assert.equal(await panel.evaluate(el => el.scrollWidth > el.clientWidth + 1), false);
    await pg.getByRole('slider', { name: '随机性' }).scrollIntoViewIfNeeded();
    await page.screenshot({ path: path.join(output, 'compact.png'), animations: 'disabled' });
    assert.deepEqual(errors, []);
    printSuccess();
  } finally {
    await browser?.close();
    await server.close();
  }
})().catch(error => { console.error(error); process.exitCode = 1; });

function printSuccess() {
  console.log('Step2API config passed mode grouping, default labels, numeric range validation, save payload, reset, and compact layout');
}
