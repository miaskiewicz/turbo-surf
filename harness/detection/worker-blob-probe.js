(async () => {
  const bytes = new Uint8Array([0, 255, 65]);
  const blob = new Blob(["A\ud800", bytes, new DataView(new Uint8Array([7, 8, 9]).buffer, 1, 1)], {type:"Text/PLAIN"});
  bytes.fill(4);
  const file = new File([blob], "a/b\ud800.txt", {type:"APPLICATION/Test", lastModified:12.9});
  const copy = structuredClone({blob, file, again:blob});
  const output = {
    globals:[typeof Blob,typeof File,typeof window,typeof document],
    interfaces:[Blob,File].map(value=>({name:value.name,length:value.length,keys:Object.getOwnPropertyNames(value.prototype),enumerable:Object.getOwnPropertyDescriptor(globalThis,value.name).enumerable})),
    blob:{size:blob.size,type:blob.type,bytes:Array.from(await blob.bytes()),text:await new Blob(["hello"]).text()},
    slices:[Array.from(await blob.slice(-3,-1,"X/Y").bytes()),Array.from(await blob.slice(9,1).bytes())],
    file:{name:file.name,lastModified:file.lastModified,type:file.type,size:file.size,path:file.webkitRelativePath},
    clone:{blob:copy.blob instanceof Blob,file:copy.file instanceof File,repeat:copy.blob===copy.again,name:copy.file.name,bytes:Array.from(await copy.blob.bytes())},
    textStream:[],stream:[],errors:[],tags:[Object.prototype.toString.call(blob),Object.prototype.toString.call(file)],
    nativeLines:await new Blob(["a\r\nb\rc\n"],{endings:"native"}).text(),
    invalidType:new Blob([], {type:"a\u007fb"}).type,
  };
  for await (const chunk of new Blob(["hello 🌎"]).textStream()) output.textStream.push(chunk);
  const reader=blob.stream().getReader();
  for(;;){const result=await reader.read();if(result.done)break;output.stream.push(...result.value)}
  for(const action of [()=>new Blob(null),()=>new Blob([], {endings:"bad"}),()=>new File([]),()=>Blob.prototype.slice.call({}),()=>new Blob([Symbol()])]){
    try{action();output.errors.push("accepted")}catch(error){output.errors.push(error.name)}
  }
  const url=URL.createObjectURL(blob);
  output.url={prefix:url.startsWith('blob:'),bytes:Array.from(await (await fetch(url)).bytes())};
  URL.revokeObjectURL(url);
  try{await fetch(url);output.url.revoked=false}catch{output.url.revoked=true}
  return output;
})()
