import {createContext, useContext, useEffect, useMemo, useState, type ReactNode} from 'react';
import Markdown, {type Components} from 'react-markdown';
import remarkGfm from 'remark-gfm';
import remarkCjkFriendly from 'remark-cjk-friendly/parseOnly';
import {Bell,BookOpen,Check,ChevronLeft,ChevronRight,Copy,Expand,ExternalLink,ImageOff,Info,Lightbulb,Mail,Megaphone,Monitor,ShieldCheck,TriangleAlert,Wrench,X} from 'lucide-react';
import {Button} from './ui';

export const kinds={
  megaphone:['团队通知',Megaphone],book:['使用指南',BookOpen],wrench:['维护通知',Wrench],
  alert:['重要提醒',TriangleAlert],shield:['安全提示',ShieldCheck],bell:['活动通知',Bell],
  monitor:['设备管理',Monitor],mail:['邮件通知',Mail],tip:['使用技巧',Lightbulb],
} as const;
export type IconKey=keyof typeof kinds;
export const kind=(name:string)=>Object.hasOwn(kinds,name)?kinds[name as IconKey]:kinds.megaphone;
export type Doc={title:string;text:string;icon:string;images:string[];author?:string};
export type Notice={id:string;root:string;at:number;publisher:string;current:boolean;pinned:boolean;text:string;document?:Doc};
export type Request=<T>(action:Record<string,unknown>)=>Promise<T>;
export const attachment=/^attachment:([0-9a-f-]{36})$/;
export function references(text:string){
  return [...new Set(Array.from(text.matchAll(/!\[[^\]\n]*\]\(attachment:([0-9a-f-]{36})\)/g),m=>m[1]))];
}

type Reading={images:string[]; load:(id:string)=>Promise<string>;open:(id:string)=>void;link:(url:string)=>void};
const ReadingContext=createContext<Reading|null>(null);
function Picture({id,alt,full=false}:{id:string;alt:string;full?:boolean}){
  const {load,open,images}=useContext(ReadingContext)!;
  const [data,setData]=useState<string>();
  const [tryAgain,retry]=useState(0);
  const allowed=images.includes(id);
  useEffect(()=>{
    setData(undefined);
    if(!allowed)return;
    let current=true;
    load(id).then(value=>{if(current)setData(value)},()=>{if(current)setData('')});
    return ()=>{current=false};
  },[id,load,allowed,tryAgain]);
  if(!allowed)return <span className="ann-failed"><ImageOff/>图片未添加</span>;
  if(data===undefined)return <span className="ann-loading" role="status">正在读取图片…</span>;
  if(!data)return <button type="button" className="ann-failed" onClick={()=>retry(n=>n+1)}><ImageOff/>图片不可用，点击重试</button>;
  const img=<img src={data} alt={alt||'公告图片'} onError={()=>setData('')}/>;
  return full?img:<button type="button" className="ann-picture" aria-label={'放大图片 '+alt} onClick={()=>open(id)}>{img}<span><Expand size={16}/></span></button>;
}

function Snippet({children}:{children?:ReactNode}){
  const [status,setStatus]=useState('复制');
  return <div className="ann-code"><pre>{children}</pre><Button kind="ghost" onClick={async e=>{
    try{await navigator.clipboard.writeText(e.currentTarget.parentElement?.querySelector('pre')?.textContent??'');setStatus('已复制')}
    catch{setStatus('请手动复制')}
  }}>{status==='已复制'?<Check/>:<Copy/>}{status}</Button></div>;
}
function InlineLink({href,children}:{href?:string;children?:ReactNode}){
  const ctx=useContext(ReadingContext)!;
  if(!href)return <>{children}</>;
  if(href==='style:underline')return <u>{children}</u>;
  if(href==='style:mark')return <mark>{children}</mark>;
  if(/^style:(blue|red|green)$/.test(href))return <span className={'ann-'+href.slice(6)}>{children}</span>;
  if(!href.startsWith('https://'))return <>{children}</>;
  return <button type="button" className="ann-url" onClick={()=>ctx.link(href)}>{children}<ExternalLink size={12}/></button>;
}
const components:Components={
  img:({src,alt})=>{
    if(typeof src==='string'&&src.startsWith('icon:')){
      const Icon=kind(src.slice(5))[1];
      return <Icon aria-label={alt||'公告图标'} size={18} className="ann-symbol"/>;
    }
    const id=typeof src==='string'?attachment.exec(src)?.[1]:null;
    return id?<Picture key={id} id={id} alt={alt||''}/>:<span className="ann-failed"><ImageOff/>{alt||'不支持外部图片'}</span>;
  },
  a:({href,children})=><InlineLink href={href}>{children}</InlineLink>,
  pre:({children})=><Snippet>{children}</Snippet>,
  table:({children})=><div className="ann-table"><table>{children}</table></div>,
  blockquote:({children})=><blockquote><Info size={17}/><div>{children}</div></blockquote>,
};
function safeUrl(raw:string,key:string){
  if(key==='src')return attachment.test(raw)||/^icon:[a-z]+$/.test(raw)?raw:'';
  if(/^style:(mark|underline|blue|red|green)$/.test(raw))return raw;
  try{const u=new URL(raw);if(u.protocol==='https:'&&!u.username&&!u.password&&raw.length<=2048)return u.href}catch{}
  return '';
}
const plugins=[remarkGfm,remarkCjkFriendly];
export function Content({doc,load,request}:{doc:Doc;load:Reading['load'];request:Request}){
  const [image,open]=useState<string>();
  const [url,link]=useState<string>();
  const [error,setError]=useState('');
  const idx=doc.images.indexOf(image??'');
  // Repeated references in the same render share an in-flight download.
  // Subsequent opens still recheck the device's permission on the server.
  const loadOnce=useMemo(()=>{
    const flights=new Map<string,Promise<string>>();
    return (id:string)=>{
      const existing=flights.get(id);
      if(existing)return existing;
      const task=load(id).finally(()=>flights.delete(id));
      flights.set(id,task);
      return task;
    };
  },[load]);
  return <ReadingContext.Provider value={{images:doc.images,load:loadOnce,open,link}}>
    <div className="ann-rich">
      <Markdown skipHtml remarkPlugins={plugins} components={components} urlTransform={safeUrl}>{doc.text}</Markdown>
    </div>
    {image&&idx>=0&&<div className="ann-lightbox" role="group" aria-label="图片预览" onClick={e=>{if(e.target===e.currentTarget)open(undefined)}}>
      <div><span>{idx+1} / {doc.images.length}</span><Button autoFocus aria-label="关闭图片" onClick={()=>open(undefined)}><X/></Button></div>
      <Button aria-label="上一张" disabled={idx<=0} onClick={()=>open(doc.images[idx-1])}><ChevronLeft/></Button>
      <Picture id={image} key={image} alt={'公告图片 '+(idx+1)} full/>
      <Button aria-label="下一张" disabled={idx>=doc.images.length-1} onClick={()=>open(doc.images[idx+1])}><ChevronRight/></Button>
    </div>}
    {url&&<div className="ann-confirm"><div role="alertdialog" aria-label="打开外部链接"><strong>在浏览器中打开此链接？</strong><p>{url}</p>
      {error&&<p role="alert">{error}</p>}
      <footer><Button autoFocus onClick={()=>{link(undefined);setError('')}}>取消</Button>
        <Button kind="primary" onClick={()=>request({kind:'link',url}).then(()=>link(undefined),e=>setError(String(e)))}>打开链接</Button></footer>
    </div></div>}
  </ReadingContext.Provider>;
}
