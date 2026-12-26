import { Check, ClipboardPaste, FileText, ListChecks, PackageCheck } from 'lucide-react';
import { useRef, useState } from 'react';
import { subscriptionExpiryDate, type ImportOptions, type ImportResult, type Unlocked } from './domain';
import { Button, Modal } from './ui';

function normalizeNumberInput(raw: string): string {
  return raw
    .replace(/[\uFF10-\uFF19]/g, ch => String.fromCharCode(ch.charCodeAt(0) - 0xFEE0))
    .trim()
    .replace(/^(?:gpt[-\s]?|#)/i, '')
    .trim();
}

export function QuickImport({busy, close, inspect, commit, updateBatch}: {
  busy: boolean; close: () => void; inspect: (input: string) => Promise<ImportResult | undefined>;
  commit: (input: string, options: ImportOptions) => Promise<ImportResult | undefined>;
  updateBatch: (ids: string[], options: ImportOptions) => Promise<Unlocked | undefined>;
}) {
  const [input, setInput] = useState('');
  const [preview, setPreview] = useState<ImportResult>();
  const [batch, setBatch] = useState<{ids: string[]; issues: ImportResult['issues']; snapshot: Unlocked}>();
  const [options, setOptions] = useState<ImportOptions>({startNumber: '', endNumber: '', subscriptionPurchaseDate: ''});
  const [saved, setSaved] = useState(false);
  const [error, setError] = useState('');
  const {startNumber, endNumber, subscriptionPurchaseDate} = options;
  const hasOptions = !!(startNumber.trim() || endNumber.trim() || subscriptionPurchaseDate);

  function changeOption(field: keyof ImportOptions, value: string) {
    setOptions(previous => ({...previous, [field]: value}));
    setError('');
    setSaved(false);
  }

  function normalizedOptions(): ImportOptions {
    return {
      ...options,
      startNumber: normalizeNumberInput(options.startNumber),
      endNumber: normalizeNumberInput(options.endNumber),
    };
  }

  async function run(save: boolean) {
    setError('');
    try {
      const result = await (save ? commit(input, normalizedOptions()) : inspect(input));
      if (!result) return;
      setPreview(result);
      if (save && result.snapshot && result.ids.length) {
        setBatch({ids: result.ids, issues: result.issues, snapshot: result.snapshot});
        setPreview(undefined);
        setInput('');
      }
    } catch (reason) {
      setError(reason instanceof Error ? reason.message : String(reason));
    }
  }

  async function saveBatch() {
    if (!batch) return;
    setError('');
    try {
      const snapshot = await updateBatch(batch.ids, normalizedOptions());
      if (snapshot) {
        setBatch({...batch, snapshot});
        setSaved(true);
      }
    } catch (reason) {
      setError(reason instanceof Error ? reason.message : String(reason));
    }
  }

  const inputArea = useRef<HTMLTextAreaElement>(null);
  const lineCount = input.split('\n').filter(line => line.trim()).length;
  function selectLine(line: number) {
    const area = inputArea.current;
    if (!area) return;
    const lines = area.value.split('\n');
    const from = lines.slice(0,line-1).reduce((sum,item)=>sum+item.length+1,0);
    area.focus();
    area.setSelectionRange(from,from+(lines[line-1]?.length ?? 0));
    area.scrollTop = Math.max(0, (line-2)*parseFloat(getComputedStyle(area).lineHeight));
  }
  const accountsById = new Map(batch?.snapshot.accounts.map(row => [row.id, row]));
  const manifest = batch?.ids.map(id => accountsById.get(id)).filter(row => row !== undefined);
  const firstNumber = batch?.snapshot.accounts.find(row => row.id === batch.ids[0])?.number;
  const lastNumber = batch?.snapshot.accounts.find(row => row.id === batch.ids.at(-1))?.number;
  const issues = batch?.issues ?? preview?.issues ?? [];
  const stage = batch ? 2 : preview ? 1 : 0;
  return <Modal title="快速导入账号" close={close} variant="editor-modal intake-modal">
    <ol className="intake-route" aria-label="导入进度">
      {['粘贴账号','核对批次','导入回执'].map((label,i)=>{
        return <li key={label} aria-current={stage===i ? 'step' : undefined} data-complete={stage>i}>
          {stage>i ? <Check size={15}/> : i===0 ? <FileText size={15}/> : i===1 ? <ListChecks size={15}/> : <PackageCheck size={15}/>} {label}</li>;
      })}
    </ol>
    <div className="modal-body import-body" data-stage={stage}>
      <section className="intake-source">
      {!batch && <><div className="intake-heading"><h3>{preview ? '导入原文' : '粘贴账号'}</h3><span>{lineCount} 行</span></div>
        <div className="intake-editor">
          <div className="intake-format" aria-label="每行的输入格式"><FileText size={14}/>
            <code>邮箱</code><i>----</i><code>密码</code><i>----</i><code>2FA</code></div>
          <textarea ref={inputArea} aria-label="导入文本" wrap="off" autoFocus rows={6} spellCheck={false} autoComplete="off"
            maxLength={512 * 1024} value={input} onChange={event => {setInput(event.target.value); setPreview(undefined); setError('');}}
            placeholder="name@example.com----你的密码----" disabled={busy}/>
        </div>
        <p className="intake-help">每行一个账号。2FA 支持 Base32 密钥或验证器链接。没有 2FA 时，保留行末的四个连字符。</p></>}
      {batch && <><div className="intake-heading"><h3>导入清单</h3><span>{batch.ids.length} 个账号</span></div>
        <ul className="intake-manifest">{manifest?.map(row=><li key={row.id}><Check size={14}/><b>{row.number}</b><span>{row.email}</span></li>)}</ul></>}
      </section>
      {(batch || preview) && <section className="intake-report"><div className="intake-heading"><h3>{batch ? '本次导入' : '核对结果'}</h3>{batch ? <PackageCheck size={19}/> : <ListChecks size={19}/>}</div>
      {(batch || preview) && <div className="import-preview" aria-live="polite">
        {batch
          ? <strong>已导入 {batch.ids.length} 条账号{issues.length ? `，跳过 ${issues.length} 条` : ''}。</strong>
          : <strong>可添加 {preview?.count} 条，跳过 {issues.length} 条</strong>}
        {firstNumber && <p className="import-number-summary">当前编号 {firstNumber}{lastNumber && firstNumber !== lastNumber ? ` 至 ${lastNumber}` : ''}</p>}
        {issues.length > 0 && <ul>{issues.map(issue => <li key={issue.line}>{batch ? <>第 {issue.line} 行 · {issue.reason}</> : <button type="button" title="在原文中选中此行" onClick={()=>selectLine(issue.line)}>第 {issue.line} 行 · {issue.reason}</button>}</li>)}</ul>}
      </div>}
      {(batch || !!preview?.count) && <fieldset className="import-batch" disabled={busy}>
        <legend>本批账号设置</legend>
        <div className="field-grid">
          <label className="field"><span>起始编号</span><input inputMode="numeric" placeholder="例如 101" value={startNumber}
            onChange={event => changeOption('startNumber', event.target.value)}/></label>
          <label className="field"><span>结束编号</span><input inputMode="numeric" placeholder="例如 120" value={endNumber}
            onChange={event => changeOption('endNumber', event.target.value)}/></label>
          <p className="import-field-hint span-two">按导入顺序分配 GPT 编号，跳过已占用的编号。范围留空时{batch ? '保留当前编号' : '自动编号'}。</p>
          <label className="field span-two"><span>订阅购买日</span><input type="date" value={subscriptionPurchaseDate}
            onChange={event => changeOption('subscriptionPurchaseDate', event.target.value)}/>
            <small>{subscriptionPurchaseDate ? `到期日 ${subscriptionExpiryDate({subscriptionPurchaseDate})}` : '应用到本批所有账号'}</small>
          </label>
        </div>
      </fieldset>}
      {saved && <p role="status">已保存本批账号的设置。</p>}
      </section>}
      {error && <p className="form-error intake-error" role="alert">{error}</p>}
    </div>
    <div className="modal-footer">
      <Button disabled={busy} onClick={close}>{batch ? '完成' : '取消'}</Button>
      {batch ? <Button kind="primary" disabled={busy || !hasOptions || saved} onClick={() => void saveBatch()}>保存批量设置</Button>
        : <><Button kind={preview?.count ? 'secondary' : 'primary'} disabled={busy || !input.trim()} onClick={() => void run(false)}>检查格式</Button>
          {!!preview?.count && <Button kind="primary" disabled={busy} onClick={() => void run(true)}><ClipboardPaste size={16}/> 导入 {preview.count} 条</Button>}</>}
    </div>
  </Modal>;
}
