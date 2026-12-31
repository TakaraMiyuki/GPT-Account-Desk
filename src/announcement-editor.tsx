import {useCallback,useEffect,useRef,useState} from 'react';
import {Bold,Italic,Underline,Highlighter,Heading2,List,ListOrdered,Quote,Link2,Table,Code2,ImagePlus,Smile,Send,Eye,PenLine,Trash2} from 'lucide-react';
import {Button} from './ui';
import {Content,kinds,kind,references,type Request,type Doc,type Notice} from './announcement-content';

const fileTypes=['image/png','image/jpeg','image/gif','image/webp'];
type Props={original?:Notice;request:Request;load:(id:string)=>Promise<string>;onSaved:(id:string)=>void;cancel:()=>void;closeSignal:number};
type Attachment={url:string;uploaded:boolean};
async function readPicture(file:File){
  if(file.size>5*1024*1024||!fileTypes.includes(file.type))throw Error('请选择不超过 5 MB 的 PNG、JPEG、WebP 或 GIF 图片。');
  const url=await new Promise<string>((resolve,reject)=>{
    const reader=new FileReader();
    reader.onload=()=>resolve(String(reader.result));
    reader.onerror=()=>reject(Error('图片读取失败。'));
    reader.readAsDataURL(file);
  });
  const img=new Image();img.src=url;
  try{await img.decode()}catch{throw Error('图片无法解码，请更换文件。')}
  if(!img.naturalWidth||img.naturalWidth*img.naturalHeight>32_000_000)throw Error('图片分辨率过高，请缩小后再添加。');
  return url;
}

export function Editor({original,request,load,onSaved,cancel,closeSignal}:Props){
  const initial=original?.document;
  const [title,setTitle]=useState(initial?.title??original?.text.split(/\r?\n/)[0].slice(0,80)??'');
  const [text,setText]=useState(initial?.text??original?.text??'');
  const [icon,setIcon]=useState(initial?.icon??'megaphone');
  const [preview,setPreview]=useState(false);
  const [discard,setDiscard]=useState(false);
  const [error,setError]=useState('');
  const [progress,setProgress]=useState('');
  const pending=useRef(false);
  const alive=useRef(true);
  const input=useRef<HTMLTextAreaElement>(null);
  const files=useRef<HTMLInputElement>(null);
  const assets=useRef(new Map<string,Attachment>());
  const [draftId]=useState(()=>crypto.randomUUID());
  const initialSignal=useRef(closeSignal);
  const [actions,setActions]=useState(false);
  const images=references(text);
  const doc:Doc={title:title.trim(),text,images,icon};
  const bytes=new TextEncoder().encode(text).length;
  const [label,Icon]=kind(icon);
  const getImage=useCallback(async(id:string)=>assets.current.get(id)?.url??load(id),[load]);
  useEffect(()=>{alive.current=true;return ()=>{alive.current=false}},[]);
  function exit(){
    if(pending.current)return;
    if(discard)setDiscard(false);
    else if(preview)setPreview(false);
    else if(title||text)setDiscard(true);
    else cancel();
  }
  useEffect(()=>{if(initialSignal.current!==closeSignal){initialSignal.current=closeSignal;exit()}},[closeSignal]);
  function insert(left:string,right='',fallback='',line=false){
    const field=input.current;
    if(!field)return;
    const start=field.selectionStart,end=field.selectionEnd,raw=field.value;
    const selected=raw.slice(start,end)||fallback;
    const prefix=(line&&start>0&&raw[start-1]!=='\n'?'\n':'')+left;
    const next=raw.slice(0,start)+prefix+selected+right+raw.slice(end);
    setText(next);setError('');setActions(false);
    requestAnimationFrame(()=>{
      field.focus();const caret=start+prefix.length;
      field.setSelectionRange(caret,caret+selected.length);
    });
  }
  async function addFiles(items:File[]){
    if(!items.length||pending.current)return;
    if(images.length+items.length>9){setError('每篇公告最多 9 张图片。');return;}
    pending.current=true;setProgress('正在读取图片…');
    try{
      const additions=await Promise.all(items.map(readPicture));
      if(!alive.current)return;
      const refs=additions.map(url=>{
        const id=crypto.randomUUID();
        assets.current.set(id,{url,uploaded:false});
        return '![图片](attachment:'+id+')';
      });
      insert(refs.join('\n\n')+'\n','', '',true);
    }catch(e){setError(String(e))}finally{pending.current=false;setProgress('')}
  }
  function validate(){
    if(!doc.title||!text.trim())return '请填写标题和公告正文。';
    if(bytes>32768)return '正文超过 32 KB，请精简后再发布。';
    if(images.length>9)return '每篇公告最多 9 张图片。';
    if(images.some(id=>!assets.current.has(id)&&!initial?.images.includes(id)))return '有图片未添加，请重新插入。';
    if(/!\[[^\]\n]*\]\((?!attachment:[0-9a-f-]{36}\)|icon:[a-z]+\))/.test(text))return '请使用插图按钮添加本地图片，不支持外部图片。';
    return '';
  }
  async function submit(){
    if(pending.current)return;
    const issue=validate();setError(issue);
    if(issue)return;
    if(!preview){setPreview(true);return;}
    pending.current=true;
    let sent=false;
    try{
      for(const [index,id] of images.entries()){
        const asset=assets.current.get(id);
        if(!asset||asset.uploaded)continue;
        setProgress('正在加密上传图片 '+(index+1)+' / '+images.length);
        await request({kind:'upload',id,data:asset.url.slice(asset.url.indexOf(',')+1)});
        if(!alive.current)return;
        asset.uploaded=true;
      }
      setProgress('正在发布…');
      sent=true;
      await request({kind:'post',id:draftId,replace:original?.id,document:doc});
      if(alive.current)onSaved(draftId);
    }catch(e){
      setError(String(e)+(sent?' 请先刷新公告核对发布结果。':''));
    }finally{pending.current=false;setProgress('')}
  }
  const tools=[
    ['二级标题',Heading2,()=>insert('## ','','小标题',true)],
    ['粗体',Bold,()=>insert('**','**','加粗文字')],
    ['斜体',Italic,()=>insert('*','*','斜体文字')],
    ['下划线',Underline,()=>insert('[','](style:underline)','下划线文字')],
    ['高亮',Highlighter,()=>insert('[','](style:mark)','重点文字')],
    ['无序列表',List,()=>insert('- ','','列表项',true)],
    ['有序列表',ListOrdered,()=>insert('1. ','','列表项',true)],
    ['提示框',Quote,()=>insert('> ','','提示内容',true)],
    ['链接',Link2,()=>insert('[','](https://)','链接文字')],
    ['表格',Table,()=>insert('| 项目 | 说明 |\n| --- | --- |\n| 内容 | 内容 |\n','','',true)],
    ['代码块',Code2,()=>insert('```\n','\n```\n','代码',true)],
    ['插入图标',Smile,()=>setActions(v=>!v)],
    ['添加图片',ImagePlus,()=>files.current?.click()],
  ] as const;
  return <>
    <div className="ann-compose">
      {!preview&&<div className="ann-fields">
        <div className="ann-title">
          <select value={icon} aria-label="公告类型" disabled={!!progress} onChange={e=>setIcon(e.target.value)}>
            {Object.entries(kinds).map(([id,[name]])=><option key={id} value={id}>{name}</option>)}
          </select>
          <input autoFocus value={title} aria-label="公告标题" maxLength={80} placeholder="填写公告标题" disabled={!!progress} onChange={e=>setTitle(e.target.value)}/>
        </div>
        <div className="ann-tools" role="toolbar" aria-label="公告排版">
          {tools.map(([name,Tool,run])=><Button key={name} className="icon-button" kind="ghost" disabled={!!progress} aria-label={name} title={name} onClick={run}><Tool size={16}/></Button>)}
          <select value="" aria-label="文字颜色" disabled={!!progress} onChange={e=>insert('[','](style:'+e.target.value+')','彩色文字')}>
            <option value="" disabled>文字颜色</option><option value="blue">蓝色</option><option value="green">绿色</option><option value="red">红色</option>
          </select>
          <input type="file" hidden ref={files} multiple accept={fileTypes.join(',')} onChange={e=>{void addFiles(Array.from(e.target.files??[]));e.target.value=''}}/>
        </div>
        {actions&&<div className="ann-palette">{Object.entries(kinds).map(([id,[name,Symbol]])=><Button kind="ghost" key={id} aria-label={name} title={name} onClick={()=>insert('!['+name+'](icon:'+id+') ')}><Symbol size={17}/></Button>)}</div>}
        <textarea aria-label="公告正文" placeholder="输入 Markdown，或用上方按钮排版。可直接粘贴截图、拖入图片。" value={text}
          onChange={e=>{setText(e.target.value);setError('')}} readOnly={!!progress}
          onDragOver={e=>e.preventDefault()} onDrop={e=>{e.preventDefault();void addFiles(Array.from(e.dataTransfer.files))}}
          onPaste={e=>{if(e.clipboardData.files.length){e.preventDefault();void addFiles(Array.from(e.clipboardData.files))}}}
          onKeyDown={e=>{if(e.ctrlKey&&!e.altKey&&['b','i'].includes(e.key.toLowerCase())){e.preventDefault();tools[e.key.toLowerCase()==='b'?1:2][2]()}}} ref={input}/>
        {images.length>0&&<div className="ann-attachments">{images.map((id,i)=><Button kind="ghost" key={id} aria-label={'移除图片 '+(i+1)} onClick={()=>{
          setText(v=>v.replace(new RegExp('!\\[[^\\]]*\\]\\(attachment:'+id+'\\)','g'),''));
          assets.current.delete(id);
        }}><Trash2 size={13}/>图片 {i+1}</Button>)}</div>}
        <small>Markdown · {bytes.toLocaleString()} / 32,768 字节 · 图片 {images.length} / 9 · 每张 5 MB</small>
      </div>}
      <section className="ann-preview" aria-label="公告预览">
        <div className="ann-kind"><Icon size={16}/>{label}<small>{preview?'发布预览':'实时预览'}</small></div>
        <h3>{title||'公告标题'}</h3>
        <Content doc={doc} load={getImage} request={request}/>
      </section>
    </div>
    {error&&<div className="ann-error" role="alert">{error}</div>}
    <footer className="modal-footer">
      <small>{progress||(original?'修改会保留上一版，并再次提醒团队成员。':'发布后，团队所有有效设备均可查看。')}</small>
      <Button disabled={!!progress} onClick={exit}>{preview?<><PenLine/>继续编辑</>:'取消'}</Button>
      <Button disabled={!!progress} kind="primary" onClick={submit}>{preview?<><Send/>确认发布</>:<><Eye/>预览公告</>}</Button>
    </footer>
    {discard&&<div className="ann-confirm"><div role="alertdialog" aria-label="放弃编辑"><strong>放弃未发布的内容？</strong>
      <footer><Button autoFocus onClick={()=>setDiscard(false)}>继续编辑</Button><Button kind="danger" onClick={cancel}>放弃编辑</Button></footer></div></div>}
  </>;
}
