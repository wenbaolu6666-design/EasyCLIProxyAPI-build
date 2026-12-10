const { chromium } = require(process.env.PLAYWRIGHT_MODULE || 'playwright');
const assert = require('node:assert/strict');

function fixture() {
  return {
    name: 'step-studio-test-fixture',
    enforce: 'pre',
    transform(source, id) {
      if (id.endsWith('/src/mocks/pluginMock.ts')) {
        const before = "    if (host.scenario !== 'empty') installed.set('request-inspector',";
        assert.ok(source.includes(before));
        source = source.replace(before,
          "    installed.set('step2api', { version: '1.0.74', sourceId: 'official' });\n" + before)
          .replace("configs: { ...(host.scenario", "configs: { step2api: { enabled: true }, ...(host.scenario");
        const metadata = "    return {\n      id, path: local";
        assert.ok(source.includes(metadata));
        source = source.replace(metadata, [
          "    if (id === 'step2api') return { id, configured: true, registered: true, enabled: true, effective_enabled: true,",
          "      path: filePath(id), supports_oauth: true, oauth_provider: 'step2api', oauth_providers: ['step2api'],",
          "      oauth_provider_entries: [{ identifier: 'step2api', name: 'Step Studio' }], supports_quota: true, quota_provider: 'step2api',",
          "      metadata: { name: 'Step Studio', version: local?.version || '' }, menus: [] };",
          metadata,
        ].join('\n'));
        return source;
      }
      if (id.endsWith('/src/mocks/browserMockRuntime.ts')) {
        const before = '    ...createQuotaMockFiles(),';
        assert.ok(source.includes(before));
        return source.replace(before, before + [
          '',
          "    { name: 'studio-fixture.json', label: 'Studio fixture account', provider: 'step2api', type: 'step2api',",
          "      oauth_provider: 'step2api', quota_plugin_id: 'step2api', auth_index: 'mock-step2api',",
          "      auth_kind: 'oauth', supports_quota: true, source: 'file', status: 'active', disabled: false },",
        ].join('\n'));
      }
    },
  };
}

(async () => {
  const { createServer } = await import('vite');
  const react = (await import('@vitejs/plugin-react')).default;
  const server = await createServer({
    configFile: false, plugins: [fixture(), react()], logLevel: 'error',
    server: { host: '127.0.0.1', port: 0, watch: null },
  });
  let browser;
  try {
    await server.listen();
    browser = await chromium.launch();
    const page = await browser.newPage({ viewport: { width: 1440, height: 960 } });
    const base = 'http://127.0.0.1:' + server.httpServer.address().port;
    await page.route('**/*', route => new URL(route.request().url()).origin === base ? route.continue() : route.abort());
    await page.addInitScript(() => localStorage.setItem('easy-cli-proxy-api.locale', 'en'));
    await page.goto(base + '/?mock=running');
    await page.locator('.app-shell').waitFor();
    const navigate = async id => page.evaluate(detail => window.dispatchEvent(new CustomEvent('app:navigate', { detail })), id);
    await navigate('plugins');
    const card = page.locator('.plugin-local-card').filter({ has: page.getByRole('heading', { name: 'Step Studio', exact: true }) });
    await card.getByText('Studio fixture account').waitFor();
    await card.getByRole('button', { name: '1 account', exact: true }).click();

    const authPage = page.locator('.real-auth-files-panel');
    const authPill = authPage.getByRole('button', { name: 'Step Studio 1', exact: true });
    await authPill.waitFor();
    assert.equal(await authPill.getAttribute('aria-pressed'), 'true');
    await authPage.locator('.auth-file-card').first().waitFor();
    assert.equal(await authPage.locator('.auth-file-card').count(), 1);
    await authPage.getByRole('searchbox').fill('Step Studio');
    assert.equal(await authPage.locator('.auth-file-card').count(), 1);

    await navigate('quota');
    const quotaPill = page.locator('.quota-provider-strip').getByRole('button', { name: 'Step Studio 1', exact: true });
    await quotaPill.click();
    assert.equal(await quotaPill.getAttribute('aria-pressed'), 'true');
    const quotaCards = page.locator('.real-quota-card');
    assert.equal(await quotaCards.count(), 1);
    await quotaCards.first().getByText('Step Studio', { exact: true }).waitFor();
    console.log('PASS: local plugin account links, credential filtering and quota display use the plugin name with stable provider IDs');
  } finally {
    await browser?.close();
    await server.close();
  }
})().catch(error => { console.error(error); process.exitCode = 1; });
