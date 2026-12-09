const { chromium } = require(process.env.PLAYWRIGHT_MODULE || 'playwright');
const assert = require('node:assert/strict');

(async () => {
  const browser = await chromium.launch({ channel: 'msedge', headless: true });
  try {
    const page = await browser.newPage({ viewport: { width: 1500, height: 900 } });
    const url = (process.env.TEST_BASE_URL || 'http://127.0.0.1:1421') + '/tests/fixtures/ranking-sources.html';
    const mine = page.locator('[data-self="true"]');
    const menu = page.getByTestId('ranking-personal-menu');
    const select = async name => {
      await menu.getByRole('combobox').click();
      await page.getByRole('option', { name, exact: true }).click();
    };
    const assertTotal = async (exact, requests) => {
      await mine.locator('[data-col="tokens"] [title="' + exact + '"]').waitFor();
      if (requests) assert.equal((await mine.locator('[data-col="requests"]').innerText()).trim(), requests);
    };
    await page.goto(url);
    await assertTotal('808,900,000');
    assert.match(await menu.innerText(), /Local All/);
    await select('Local Filtered');
    assert.equal(await mine.count(), 0);
    await assertTotal('5,113,370', '68');
    await select('Official Data');
    await assertTotal('76,840,000');
    await select('Local All');
    await assertTotal('808,900,000');
    await page.reload();
    await assertTotal('808,900,000');
    await page.getByTestId('ranking-period-tabs').getByText('Yesterday', { exact: true }).click();
    await assertTotal('2,000,000');
    await page.goto(url + '?catalog-error');
    await select('Local Filtered');
    await page.getByText('Local data for your row is unavailable. Refresh to retry.', { exact: true }).waitFor();
    assert.equal(await mine.count(), 0);
    await select('Official Data');
    await assertTotal('76,840,000');
    console.log('Verified local all, catalog filtering, official row, delayed reads, yesterday, preference and catalog-error recovery');
  } finally {
    await browser.close();
  }
})().catch(error => { console.error(error); process.exitCode = 1; });
