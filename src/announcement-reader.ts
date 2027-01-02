import {invoke} from '@tauri-apps/api/core';
import {useEffect,useMemo} from 'react';
import type {DeviceState} from './domain';
import type {Notice,Request} from './announcement-content';

type Page={entries:Notice[];damaged:number;before?:number|null;epoch:number;latest:string|null};
// Enough for all nine 5 MiB attachments of one notice, including base64 overhead.
const maxChars=64*1024*1024;
const maxImages=24;

function createReader(device:string,generation:number,epoch:number) {
  const request:Request=action=>invoke('bulletin',{device,generation,action});
  const images=new Map<string,string>();
  const archive=new Map<number,Page>();
  const flights=new Map<string,Promise<string>>();
  let size=0, revision=0, started=false;
  let first:Promise<Page>|undefined;

  function clear(){
    revision++;
    images.clear();
    archive.clear();
    flights.clear();
    size=0;
    first=undefined;
    started=false;
  }

  // Every opening checks the live list before displaying any attachment. A
  // withdrawn root disappears from the list, including its historical versions.
  function page(before?:number|null):Promise<Page>{
    if(before!=null){
      // Only reached after the first page has authorized this view. The server
      // advances the epoch on any change, including edits and withdrawals.
      const cached=archive.get(before);
      if(cached)return Promise.resolve(cached);
      const version=revision;
      return request<Page>({kind:'list',before}).then(result=>{
        if(version===revision&&result.epoch===epoch&&!result.damaged&&archive.size<9)
          archive.set(before,result);
        return result;
      });
    }
    if(first)return first;
    started=true;
    const task=request<Page>({kind:'list'}).then(result=>{
      if(first===task&&result.epoch!==epoch)clear();
      return result;
    }).catch(error=>{
      if(first===task)clear();
      throw error;
    }).finally(()=>{if(first===task)first=undefined;});
    first=task;
    return task;
  }

  function remove(key:string){
    size-=images.get(key)?.length??0;
    images.delete(key);
  }
  function picture(root:string,id:string,retry=false):Promise<string>{
    const key=root+'/'+id;
    if(retry)remove(key);
    const cached=images.get(key);
    if(cached){
      images.delete(key);
      images.set(key,cached);
      return Promise.resolve(cached);
    }
    const pending=flights.get(key);
    if(pending)return pending;
    const task=request<string>({kind:'image',root,id}).then(data=>{
      if(flights.get(key)===task&&data&&data.length<=maxChars){
        images.set(key,data);
        size+=data.length;
        while(images.size>maxImages||size>maxChars)remove(images.keys().next().value!);
      }
      return data;
    }).finally(()=>{if(flights.get(key)===task)flights.delete(key);});
    flights.set(key,task);
    return task;
  }

  async function warm(){
    if(started||!navigator.onLine)return;
    const version=revision;
    const result=await page();
    const latest=result.entries.find(row=>row.current&&row.id===result.latest);
    if(!latest?.document)return;
    // One background transfer at a time. Never scan old pages or mark anything read.
    for(const id of latest.document.images){
      if(version!==revision||!navigator.onLine)return;
      await picture(latest.root,id);
    }
  }
  return {request,page,picture,warm,clear,refreshArchive:()=>archive.clear()};
}

export type AnnouncementReader=ReturnType<typeof createReader>;

// Owned by the unlocked workspace, not the dialog. Nothing here goes to Web Storage.
export function useAnnouncementReader(space:DeviceState|null|undefined,generation:number|undefined){
  const device=space?.device, epoch=space?.announcementEpoch;
  const enabled=space?.enabled&&!space.suspended;
  const latest=space?.announcement?.id;
  const reader=useMemo(()=>enabled&&device&&epoch!=null&&generation!=null
    ? createReader(device,generation,epoch):undefined,
    [enabled,device,generation,epoch,space?.server,latest]);
  useEffect(()=>{
    if(!reader)return;
    const warm=()=>{void reader.warm().catch(()=>{});};
    const timer=latest?window.setTimeout(warm,600):undefined;
    if(latest)window.addEventListener('online',warm);
    return ()=>{
      window.clearTimeout(timer);
      window.removeEventListener('online',warm);
      reader.clear();
    };
  },[reader,latest]);
  return reader;
}
