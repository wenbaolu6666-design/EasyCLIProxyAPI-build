import type { PluginConfigField, PluginConfigObject } from '../services/plugins';

type Text = readonly [zh: string, en: string];
type Range = { min: number; max: number; step: number; initial: number };
type Field = { title: Text; hint: Text; legacy?: string; initial?: boolean | string; range?: Range };

const thinking: Field = {
  title: ['思考模式', 'Thinking mode'],
  hint: ['开启后，模型会在回答前推理，通常更耗时。', 'Allow the model to reason before answering. This can increase latency.'],
  legacy: 'default_thinking', initial: true,
};
const effort: Field = {
  title: ['思考强度', 'Thinking effort'],
  hint: ['档位越高，通常思考越久。可用档位随模型变化。', 'Higher settings usually take longer. Available levels vary by model.'],
  legacy: 'default_effort', initial: 'medium',
};

const fieldSpec: Record<string, Field> = {
  playground_thinking: thinking,
  playground_effort: effort,
  playground_web_search: {
    title: ['联网搜索', 'Web search'],
    hint: ['允许模型查找网页，适合需要最新资料的提问。', 'Let the model search the web for questions that need current information.'],
    legacy: 'default_web_search', initial: true,
  },
  playground_temperature: {
    title: ['随机性', 'Temperature'],
    hint: ['越低越稳定，越高越多样。', 'Lower values make replies more consistent. Higher values allow more variation.'],
    range: { min: 0, max: 1, step: .01, initial: 1 },
  },
  playground_top_p: {
    title: ['核采样', 'Top-p sampling'],
    hint: ['值越低，模型从越少的候选词中选取。', 'Lower values narrow the pool of likely tokens.'],
    range: { min: 0, max: 1, step: .01, initial: .95 },
  },
  playground_max_tokens: {
    title: ['输出上限', 'Output token limit'],
    hint: ['限制单次回答最多可以生成多少 Token。', 'Limit the number of tokens generated in one answer.'],
    range: { min: 1, max: 64000, step: 1, initial: 64000 },
  },
  playground_frequency_penalty: {
    title: ['重复惩罚', 'Repetition penalty'],
    hint: ['值越高，模型越少重复已经出现的词。', 'Higher values make repeated tokens less likely.'],
    range: { min: 0, max: 2, step: .01, initial: 0 },
  },
  task_thinking: thinking,
  task_effort: effort,
  base_url: { title: ['Studio 地址', 'Studio URL'], hint: ['用于连接阶跃 AI Studio 的服务地址。', 'The server address used to reach StepFun AI Studio.'] },
  studio_max_concurrency: { title: ['同时运行数', 'Concurrent requests'], hint: ['允许同时发送到 Studio 的最大请求数。', 'Maximum number of simultaneous Studio requests.'] },
  studio_slot_wait_seconds: { title: ['本地排队时间（秒）', 'Local queue wait (seconds)'], hint: ['本地并发占满后，等待可用槽位的时间。', 'How long to wait for a local request slot.'] },
  upstream_concurrency_wait_seconds: { title: ['上游繁忙等待（秒）', 'Upstream busy wait (seconds)'], hint: ['Studio 返回并发已满后，允许等待的时间。', 'How long to wait if Studio reports full concurrency.'] },
  browser_path: { title: ['授权浏览器路径', 'Sign-in browser path'], hint: ['留空时自动选择已安装的浏览器。', 'Leave empty to select an installed browser automatically.'] },
};

export const studioEffortLabels: Record<string, Text> = {
  auto: ['按模型默认', 'Model default'],
  low: ['低', 'Low'],
  medium: ['中', 'Medium'],
  high: ['高', 'High'],
  xhigh: ['极高', 'Extra high'],
  max: ['最高', 'Maximum'],
};

export const studioField = (name: string): Field | undefined =>
  Object.prototype.hasOwnProperty.call(fieldSpec, name) ? fieldSpec[name] : undefined;

export const studioInherited = (field: Field, config: PluginConfigObject) => {
  const value = field.legacy ? config[field.legacy] : undefined;
  return typeof value === typeof field.initial ? value : field.initial;
};

export function studioConfigGroups(fields: PluginConfigField[]) {
  const classified = [
    { key: 'playground', title: ['Playground', 'Playground'], hint: ['适用于 -playground 模型和旧的无后缀调用。', 'For -playground models and existing unsuffixed model names.'] },
    { key: 'task', title: ['新建任务', 'Task'], hint: ['适用于 -task 模型。Studio 工作区负责执行内置工具。', 'For -task models. The Studio workspace runs its built-in tools.'] },
    { key: 'connection', title: ['连接与运行', 'Connection and runtime'], hint: ['两种模式共用。', 'Shared by both modes.'] },
  ] as const;
  return classified.map(group => ({
    ...group,
    fields: fields.filter(field => {
      if (group.key === 'connection') return !/^(?:playground|task)_/.test(field.name);
      return field.name.startsWith(group.key + '_');
    }),
  })).filter(group => group.fields.length);
}
