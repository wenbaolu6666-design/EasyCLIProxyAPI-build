import '../../../src/styles/layers.css';
import '../../../src/styles/index.css';
import { useState } from 'react';
import { createRoot } from 'react-dom/client';
import { I18nProvider } from '../../../src/i18n';
import { PluginConfigDialog } from '../../../src/pages/PluginConfigDialog';
import { pluginsApi, type PluginConfigField, type PluginListEntry } from '../../../src/services/plugins';

const effortValues = ['auto', 'low', 'medium', 'high', 'xhigh', 'max'];
const configFields: PluginConfigField[] = [
  ['playground_thinking', 'boolean'],
  ['playground_effort', 'enum'],
  ['playground_web_search', 'boolean'],
  ['playground_temperature', 'number'],
  ['playground_top_p', 'number'],
  ['playground_max_tokens', 'integer'],
  ['playground_frequency_penalty', 'number'],
  ['task_thinking', 'boolean'],
  ['task_effort', 'enum'],
  ['base_url', 'string'],
].map(([name, type]) => ({ name, type, description: '', enumValues: type === 'enum' ? effortValues : [] }));

const plugin: PluginListEntry = {
  id: 'step2api', path: 'plugins/step2api.dll', enabled: true, configured: true, registered: true,
  effectiveEnabled: true, supportsOAuth: true, supportsQuota: true, logo: '', configFields, menus: [],
  metadata: { name: 'Step2API', version: 'test', author: 'fixture', githubRepository: '', logo: '', configFields },
};

pluginsApi.getConfig = async () => ({
  enabled: true, default_thinking: true, default_effort: 'high', default_web_search: false,
  playground_top_p: .8, task_thinking: false, base_url: 'https://studio.stepfun.com',
});
pluginsApi.patchConfig = async (_id, patch) => {
  document.body.dataset.savedConfig = JSON.stringify(patch);
  return { status: 'ok' };
};

function Fixture() {
  const [open, setOpen] = useState(true);
  return <I18nProvider syncNativeLocale={false}>
    {open && <PluginConfigDialog plugin={plugin} onClose={() => setOpen(false)} onSaved={() => {}} />}
  </I18nProvider>;
}

createRoot(document.getElementById('root')!).render(<Fixture />);
