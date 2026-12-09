import { createRoot } from 'react-dom/client';
import { mockIPC } from '@tauri-apps/api/mocks';
import { I18nProvider } from '../../src/i18n';
import { ConfirmationProvider } from '../../src/components/ConfirmationDialog';
import { createRankingMock } from '../../src/mocks/rankingMock';
import { RankingPage } from '../../src/pages/ranking/RankingPage';
import { initializeWindowActivity } from '../../src/services/windowActivity';
import '../../src/styles/index.css';

localStorage.setItem('easy-cli-proxy-api.locale', 'en');
const ranking = createRankingMock('running');
mockIPC(async (command, args) => {
  const payload = (args ?? {}) as Record<string, unknown>;
  if (command === 'main_window_active') return true;
  if (command === 'plugin:event|listen') return 1;
  if (command === 'get_ranking_local_metrics') {
    await new Promise(resolve => setTimeout(resolve, 400));
    if (payload.mode === 'filtered' && location.search.includes('catalog-error')) throw new Error('Catalog unavailable');
    const local = ranking.handle(command, payload) as object;
    const total = payload.period === 'yesterday' ? '2000000' : payload.mode === 'all' ? '808900000' : '5113370';
    return { ...local, total_tokens: total, request_count: payload.mode === 'all' ? '2567' : '68' };
  }
  return ranking.handle(command, payload) ?? null;
});
void initializeWindowActivity();
createRoot(document.getElementById('root')!).render(<I18nProvider><ConfirmationProvider><RankingPage /></ConfirmationProvider></I18nProvider>);
