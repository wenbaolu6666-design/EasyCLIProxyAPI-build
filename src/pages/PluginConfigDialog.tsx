import { useEffect, useId, useMemo, useRef, useState } from 'react';
import { LoaderCircle, Settings2, X } from 'lucide-react';
import { useConfirmation } from '../components/ConfirmationDialog';
import { Dialog } from '../components/Dialog';
import { Notice } from '../components/Notice';
import { Select } from '../components/Select';
import { Switch } from '../components/Switch';
import { useI18n } from '../i18n';
import { pluginConfigText, type PluginConfigMessage } from '../i18n/pluginConfig';
import { buildPluginConfigDraft, buildPluginConfigPatch, normalizePluginConfigFieldType, type PluginConfigDraft, type PluginDraftValue } from '../services/pluginConfigDraft';
import { pluginsApi, type PluginConfigField, type PluginConfigObject, type PluginListEntry } from '../services/plugins';
import { errorMessage } from './PluginShared';
import { studioConfigGroups, studioEffortLabels, studioField, studioInherited } from './step2apiConfig';
import { createTraditionalMessages } from '../i18n/traditional';
import './PluginConfigDialog.css';

const hasOwn = (obj: object, key: string) => Object.prototype.hasOwnProperty.call(obj, key);
const customConfig = (c: PluginConfigObject): PluginConfigObject => Object.fromEntries(Object.entries(c).filter(([k]) => k !== 'enabled' && k !== 'priority'));

export function PluginConfigDialog({ plugin, onClose, onSaved }: { plugin: PluginListEntry; onClose: () => void; onSaved: () => void }) {
  const { t, locale } = useI18n();
  const pt = (key: PluginConfigMessage) => pluginConfigText(key, locale);
  const id = useId();
  const localized = ([zh, en]: readonly [string, string]) =>
    locale === 'zh-TW' ? createTraditionalMessages({ text: zh }).text : locale.startsWith('zh') ? zh : en;
  const [draft, setDraft] = useState<PluginConfigDraft | null>(null);
  const [raw, setRaw] = useState('{}');
  const [original, setOriginal] = useState<PluginConfigObject>({});
  const [rawTouched, setRawTouched] = useState(false);
  const [rawError, setRawError] = useState('');
  const [loading, setLoading] = useState(true);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState('');
  const [attempt, setAttempt] = useState(0);
  const { askConfirmation, confirmationDialog } = useConfirmation();
  const request = useRef(0), pending = useRef(false), formRef = useRef<HTMLFormElement>(null);
  const fields = useMemo(() => plugin.configFields.filter(f => f.name !== 'enabled' && f.name !== 'priority'), [plugin.configFields]);
  const studioModes = plugin.id === 'step2api' && fields.some(field => field.name.startsWith('playground_'));
  const studioGroups = studioModes ? studioConfigGroups(fields) : [];
  const effortLabel = (value: string) => studioEffortLabels[value] ? localized(studioEffortLabels[value]) : value;


  useEffect(() => {
    const gen = ++request.current;
    setLoading(true); setDraft(null); setError(''); setRawError(''); setRawTouched(false);
    void pluginsApi.getConfig(plugin.id).then(cfg => {
      if (request.current !== gen) return;
      setDraft(buildPluginConfigDraft({ enabled: plugin.enabled, configFields: fields }, cfg));
      const custom = customConfig(cfg); setOriginal(custom); setRaw(JSON.stringify(custom, null, 2));
    }).catch(r => { if (request.current === gen) setError(errorMessage(r)); })
      .finally(() => { if (request.current === gen) setLoading(false); });
    return () => { request.current += 1; };
  }, [plugin.id, plugin.enabled, fields, attempt]);

  const dirty = Boolean(draft && (draft.enabledTouched || draft.priorityTouched || Object.values(draft.touchedFields).some(Boolean) || rawTouched));
  const close = async () => {
    if (pending.current || confirmationDialog) return;
    if (dirty && !await askConfirmation({ title: pt('discard'), message: pt('unsaved'), confirmText: pt('discard'), cancelText: pt('keepEditing'), variant: 'danger' })) return;
    onClose();
  };
  const changeDraft = (fn: (cur: PluginConfigDraft) => PluginConfigDraft) => { setDraft(c => (c ? fn(c) : c)); setError(''); };
  const changeField = (name: string, value: PluginDraftValue) => changeDraft(c => ({
    ...c, values: { ...c.values, [name]: value }, touchedFields: { ...c.touchedFields, [name]: true }, errors: { ...c.errors, [name]: '' },
  }));

  const save = async () => {
    if (!draft || loading || pending.current || !dirty) return;
    const { patch, errors } = buildPluginConfigPatch(draft, fields, key => pt(key.replace('plugin_management.', '') as PluginConfigMessage));
    const removeKeys: string[] = [];
    if (studioModes) {
      for (const field of fields) {
        const range = studioField(field.name)?.range;
        const value = patch[field.name];
        if (range && typeof value === 'number' && (value < range.min || value > range.max)) {
          errors[field.name] = localized([
            '请输入 ' + range.min + ' 至 ' + range.max + ' 之间的值。',
            'Enter a value from ' + range.min + ' to ' + range.max + '.',
          ]);
        }
      }
    }

    let nextRawError = '';
    if (!fields.length && rawTouched) {
      try {
        const parsed: unknown = JSON.parse(raw);
        if (!parsed || typeof parsed !== 'object' || Array.isArray(parsed)) nextRawError = pt('expected_object');
        else if (hasOwn(parsed, 'enabled') || hasOwn(parsed, 'priority')) nextRawError = pt('reserved');
        else {
          const custom = parsed as PluginConfigObject;
          for (const key of new Set([...Object.keys(original), ...Object.keys(custom)])) {
            if (!hasOwn(custom, key)) removeKeys.push(key);
            else if (JSON.stringify(original[key]) !== JSON.stringify(custom[key])) Object.defineProperty(patch, key, { value: custom[key], enumerable: true, configurable: true, writable: true });
          }
        }
      } catch { nextRawError = pt('invalid_json'); }
    }
    setDraft(c => (c ? { ...c, errors } : c)); setRawError(nextRawError);
    if (Object.keys(errors).length || nextRawError) {
      setError(pt('invalid'));
      window.requestAnimationFrame(() => formRef.current?.querySelector<HTMLElement>('[aria-invalid="true"]')?.focus());
      return;
    }
    if (!Object.keys(patch).length && !removeKeys.length) { onClose(); return; }
    pending.current = true; setSaving(true); setError('');
    const gen = request.current;
    try {
      await pluginsApi.patchConfig(plugin.id, patch, !fields.length && rawTouched ? { nullMeansDelete: false, removeKeys } : undefined);
      if (request.current === gen) { onSaved(); onClose(); }
    } catch (r) { if (request.current === gen) setError(`${pt('saveFailed')}: ${errorMessage(r)}`); }
    finally { pending.current = false; if (request.current === gen) setSaving(false); }
  };

  const renderField = (field: PluginConfigField, index: number) => {
    if (!draft) return null;
    const type = normalizePluginConfigFieldType(field), value = draft.values[field.name], fid = `${id}-field-${index}`;
    const err = hasOwn(draft.errors, field.name) ? draft.errors[field.name] : '';
    const props = { id: fid, 'aria-invalid': Boolean(err), 'aria-describedby': `${fid}-hint${err ? ` ${fid}-error` : ''}` };
    const textVal = typeof value === 'string' ? value : '';
    const studio = studioModes ? studioField(field.name) : undefined;
    const range = studio?.range;
    const label = studio ? localized(studio.title) : field.name;
    const inherited = studio && studioInherited(studio, original);
    const boolSelection = draft.touchedFields[field.name] === true
      ? value === '' ? '' : String(value === true)
      : typeof original[field.name] === 'boolean' ? String(value === true) : '';
    const useDefault = localized(['使用默认值', 'Use default']);
    const inheritedLabel = studio ? localized(['沿用默认', 'Inherit default']) : pt('inherit');
    const chosen = textVal.trim() ? Number(textVal) : range?.initial;
    const slide = range && typeof chosen === 'number' && Number.isFinite(chosen)
      ? Math.min(range.max, Math.max(range.min, chosen))
      : range?.initial;
    return (
      <div className="plugin-config-field" key={field.name}>
        <label htmlFor={fid}><span>{label}</span>{studio ? range && <small>{range.min}–{range.max}{field.name.endsWith('max_tokens') ? ' Token' : ''}</small> : <code>{type}</code>}</label>
        {range ? (
          <div className="studio-config-number">
            <input type="range" min={range.min} max={range.max} step={range.step} value={slide}
              aria-label={label} aria-describedby={props['aria-describedby']} onChange={e => changeField(field.name, e.currentTarget.value)} />
            <input {...props} type="number" min={range.min} max={range.max} step={range.step === 1 ? 1 : 'any'}
              placeholder={String(range.initial)} value={textVal} onChange={e => changeField(field.name, e.currentTarget.value)} />
            <button type="button" className="secondary-button compact-button" disabled={!textVal}
              aria-label={useDefault + ' · ' + label} onClick={() => changeField(field.name, '')}>{useDefault}</button>
          </div>
        ) : type === 'boolean' ? (
          <Select {...props} value={boolSelection} onChange={e => changeField(field.name, e.currentTarget.value === '' ? '' : e.currentTarget.value === 'true')}>
            <option value="" disabled={!studio}>{typeof inherited === 'boolean'
              ? inheritedLabel + ' · ' + t(inherited ? 'common.enable' : 'common.disable') : inheritedLabel}</option>
            <option value="true">{t('common.enable')}</option><option value="false">{t('common.disable')}</option>
          </Select>
        ) : type === 'enum' ? (
          <Select {...props} value={textVal} onChange={e => changeField(field.name, e.currentTarget.value)}>
            <option value="">{inheritedLabel}{typeof inherited === 'string' ? ' · ' + effortLabel(inherited) : ''}</option>
            {textVal && !field.enumValues.includes(textVal) ? <option value={textVal}>{textVal}</option> : null}
            {field.enumValues.map(opt => <option key={opt} value={opt}>{studio ? effortLabel(opt) : opt}</option>)}
          </Select>
        ) : type === 'array' || type === 'object'
          ? <textarea {...props} rows={5} spellCheck={false} autoComplete="off" value={textVal} placeholder={type === 'array' ? '[]' : '{}'} onChange={e => changeField(field.name, e.currentTarget.value)} />
          : <input {...props} type="text" inputMode={type === 'number' ? 'decimal' : type === 'integer' ? 'numeric' : undefined} autoComplete="off" spellCheck={false} value={textVal} onChange={e => changeField(field.name, e.currentTarget.value)} />}
        <small id={fid + '-hint'}>{studio ? localized(studio.hint) : field.description}{range ? ' ' + localized(['Studio 默认 ' + range.initial + '。', 'Studio default ' + range.initial + '.']) : ''}</small>
        {err ? <small className="plugin-config-error" id={`${fid}-error`}>{err}</small> : null}
      </div>
    );
  };

  return <><Dialog className="config-dialog plugin-config-dialog" backdropClassName="plugin-config-backdrop" labelledBy={`${id}-title`} busy={loading || saving} onClose={close} onBackdropClose={close} closeDisabled={saving} dismissOnBackdrop>
    <header className="config-dialog-heading">
      <div><h2 id={`${id}-title`}><Settings2 size={20} aria-hidden="true" />{pt('title')}</h2><p>{plugin.metadata?.name || plugin.id}</p></div>
      <button type="button" className="icon-button quiet" disabled={saving} onClick={close} aria-label={t('common.close')}><X size={18} /></button>
    </header>
    <form ref={formRef} onSubmit={e => { e.preventDefault(); void save(); }} noValidate>
      {studioModes && draft ? <nav className="studio-config-links" aria-label={localized(['配置分组', 'Configuration sections'])}>
        {studioGroups.map(group => <button key={group.key} type="button" className="secondary-button compact-button"
          onClick={() => {
            const heading = document.getElementById(id + '-' + group.key);
            heading?.scrollIntoView({ block: 'start' });
            heading?.focus({ preventScroll: true });
          }}>{localized(group.title)}</button>)}
      </nav> : null}
      <div className="plugin-config-body">
        {loading ? <Notice className="plugin-config-loading" tone="info" variant="text" icon={false}><LoaderCircle size={20} className="spin" />{t('common.loading')}</Notice> : draft ? <fieldset disabled={saving}>
          <div className="plugin-config-common">
            <label className="plugin-config-toggle"><Switch checked={draft.enabled} onChange={e => { const checked = e.currentTarget.checked; changeDraft(c => ({ ...c, enabled: checked, enabledTouched: true })); }} /><span>{pt('enabled')}</span></label>
            <small>{pt('enabledHint')}</small>
            <div className="plugin-config-field">
              <label htmlFor={`${id}-priority`}>{pt('priority')}</label>
              <input id={`${id}-priority`} type="text" inputMode="numeric" value={draft.priority} aria-invalid={Boolean(draft.errors.priority)} aria-describedby={`${id}-priority-hint${draft.errors.priority ? ` ${id}-priority-error` : ''}`}
                onChange={e => { const priority = e.currentTarget.value; changeDraft(c => ({ ...c, priority, priorityTouched: true, errors: { ...c.errors, priority: '' } })); }} />
              <small id={`${id}-priority-hint`}>{pt('priorityHint')}</small>
              {draft.errors.priority ? <small className="plugin-config-error" id={`${id}-priority-error`}>{draft.errors.priority}</small> : null}
            </div>
          </div>
          {studioModes ? <div className="studio-config-groups">
            <p>{localized(['设置按模型后缀生效，单次请求中的显式参数优先。', 'Settings apply by model suffix. Explicit parameters in a request take precedence.'])}</p>
            {studioGroups.map(group => <section className="studio-config-group" key={group.key} aria-labelledby={id + '-' + group.key}>
              <h3 id={id + '-' + group.key} tabIndex={-1}>{localized(group.title)}</h3>
              <p>{localized(group.hint)}</p>
              <div className="studio-config-fields">{group.fields.map(field => renderField(field, fields.indexOf(field)))}</div>
            </section>)}
          </div> : fields.length ? <section className="plugin-config-parameters"><h3>{pt('fields')}</h3><p>{pt('fieldsHint')}</p>{fields.map(renderField)}</section> : (
            <div className="plugin-config-field plugin-config-parameters">
              <label htmlFor={`${id}-raw`}>{pt('raw')}</label><small id={`${id}-raw-hint`}>{pt('rawHint')}</small>
              <textarea id={`${id}-raw`} rows={10} value={raw} spellCheck={false} autoComplete="off" aria-invalid={Boolean(rawError)} aria-describedby={`${id}-raw-hint${rawError ? ` ${id}-raw-error` : ''}`}
                onChange={e => { setRaw(e.currentTarget.value); setRawTouched(true); setRawError(''); setError(''); }} />
              {rawError ? <small className="plugin-config-error" id={`${id}-raw-error`}>{rawError}</small> : null}
            </div>
          )}
        </fieldset> : null}
      </div>
      <footer className="plugin-config-footer">
        {error ? <Notice tone="error" variant="text">{!draft && !loading ? `${pt('loadFailed')}: ` : ''}{error}</Notice> : null}
        <div className="plugin-config-actions">
          <button type="button" className="secondary-button compact-button" disabled={saving} onClick={close}>{t('common.cancel')}</button>
          {!loading && !draft
            ? <button type="button" className="primary-button compact-button" onClick={() => setAttempt(v => v + 1)}>{pt('retry')}</button>
            : <button type="submit" className="primary-button compact-button" disabled={loading || saving || !dirty}>{saving ? <LoaderCircle size={16} className="spin" /> : null}{t(saving ? 'common.saving' : 'common.save')}</button>}
        </div>
      </footer>
    </form>
  </Dialog>{confirmationDialog}</>;
}
