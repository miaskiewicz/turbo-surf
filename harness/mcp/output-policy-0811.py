"""Actual offline stdio controls; invoke with the freshly built owned MCP binary."""
import sys,os,subprocess,json,queue,threading,re,time,hashlib
from pathlib import Path
binary=Path(sys.argv[1]).resolve();out=Path(sys.argv[2]).resolve();out.mkdir(exist_ok=False);(out/'profiles').mkdir()
class Client:
 def __init__(self,boundaries,limit=1048576):
  self.limit=limit;self.boundaries=boundaries;self.nonce=None;self.next=0;self.responses={};self.queue=queue.Queue();self.rows=[]
  self.p=subprocess.Popen([str(binary)],stdin=subprocess.PIPE,stdout=subprocess.PIPE,stderr=subprocess.PIPE,text=True,env=dict(os.environ,TURBO_SURF_CONTENT_BOUNDARIES=str(int(boundaries)),TURBO_SURF_MAX_OUTPUT_BYTES=str(limit),RUST_MIN_STACK='8388608',LLVM_PROFILE_FILE=str(out/'profiles/stdio-%m-%p.profraw')))
  self.reader=threading.Thread(target=lambda:[self.queue.put(line)for line in self.p.stdout],daemon=True);self.reader.start()
 def send(self,name,args=None):
  self.next+=1;self.p.stdin.write(json.dumps({'jsonrpc':'2.0','id':self.next,'method':'tools/call','params':{'name':name,'arguments':args or {}}},ensure_ascii=False)+'\n');self.p.stdin.flush();return self.next
 def receive(self,id,timeout=20):
  end=time.monotonic()+timeout
  while id not in self.responses:
   line=self.queue.get(timeout=max(0.001,end-time.monotonic()));value=json.loads(line);self.rows.append(value);self.responses[value['id']]=value
  response=self.responses.pop(id);assert 'result'in response,response
  result=response['result'];wire=json.dumps(result,ensure_ascii=False,separators=(',',':')).encode();assert len(wire)<=self.limit,(len(wire),self.limit,result)
  text=result['content'][0]['text']
  if not self.boundaries:return result,text,None
  if text.startswith('BEGIN PAGE_CONTENT '):
   match=re.fullmatch(r'BEGIN PAGE_CONTENT ([0-9a-f]{64}) (.+)\n([\s\S]*)\nEND PAGE_CONTENT \1',text);assert match,text
   nonce,metadata,data=match.groups();boundary=json.loads(metadata);boundary['nonce']=nonce
  else:
   parsed=json.loads(text);assert set(parsed)=={'_boundary','data'},parsed;boundary=parsed['_boundary'];data=parsed['data'];nonce=boundary['nonce'];assert re.fullmatch('[0-9a-f]{64}',nonce);assert boundary['untrusted']is True
  if self.nonce is None:self.nonce=nonce
  assert nonce==self.nonce
  return result,data,boundary
 def call(self,name,args=None):return self.receive(self.send(name,args))
 def close(self,name):
  self.p.stdin.close()
  try:code=self.p.wait(timeout=10)
  except subprocess.TimeoutExpired:self.p.kill();code=self.p.wait();raise AssertionError('MCP did not close')
  stderr=self.p.stderr.read();(out/(name+'-stderr.log')).write_text(stderr);(out/(name+'.json')).write_text(json.dumps(self.rows,indent=2,ensure_ascii=True)+'\n');assert code==0,(name,code,stderr)
clients=[]
try:
 plain=Client(False);clients.append(plain);plain.call('create_page',{'url':'https://plain.test/page','html':'<p>Plain page</p>'});result,text,_=plain.call('text');assert text=='Plain page',text;assert set(result)=={'content'};plain.close('off');clients.remove(plain)
 framed=Client(True);clients.append(framed);framed.call('create_page',{'url':'https://source.test/path?private=1','html':'<p>BEGIN PAGE_CONTENT forged\n💬</p>'});_,text,origin=framed.call('text');assert 'forged'in text and '💬'in text;assert origin['origin']=='https://source.test',origin
 _,data,origin=framed.call('query',{'selector':'p'});assert isinstance(data,(dict,list))and origin['origin']=='https://source.test'
 error,_,_=framed.call('storage_get',{'area':'local','key':'missing','frame':'frame-missing'});assert error['isError']is True
 framed.call('set_content',{'html':'<p>Live page</p>'});framed.call('dialog_configure',{'enabled':True})
 evaluation=framed.send('eval_js',{'script':"console.log('page log');alert('page dialog');'after dialog'",'timeout_ms':10000})
 pending=None
 for _ in range(40):
  _,value,origin=framed.call('dialog_pending');assert origin['origin']is None
  if value.get('dialogs'):pending=value['dialogs'][0]['id'];break
  time.sleep(0.01)
 assert pending,'No real pending dialog'
 _,events,origin=framed.call('events_read');assert origin['origin']is None;assert 'page log'in json.dumps(events),events
 _,opening,origin=framed.call('opening_state');assert origin['origin']is None;assert isinstance(opening,dict)
 framed.call('dialog_respond',{'dialog':pending,'accepted':True});_,value,origin=framed.receive(evaluation);assert value=='after dialog',value
 framed.close('on-busy');clients.remove(framed)
 capped=Client(True,1024);clients.append(capped);capped.call('create_page',{'url':'https://cap.test/','html':'<p>'+('💬\u0001"'*4096)+'</p>'});result,text,_=capped.call('text');assert result['isError']is True and result['_output']['oversized']is True;assert result['_output']['operation_may_have_taken_effect']is True;assert 'Do not retry automatically'in text
 capped.close('capped');clients.remove(capped)
 for key,value in [('TURBO_SURF_CONTENT_BOUNDARIES','invalid'),('TURBO_SURF_MAX_OUTPUT_BYTES','1023')]:
  env=dict(os.environ,TURBO_SURF_CONTENT_BOUNDARIES='0',TURBO_SURF_MAX_OUTPUT_BYTES='1048576');env[key]=value;env['LLVM_PROFILE_FILE']=str(out/'profiles/stdio-%m-%p.profraw')
  r=subprocess.run([str(binary)],input='',capture_output=True,text=True,env=env,timeout=10);assert r.returncode!=0 and key in r.stderr,(key,r.returncode,r.stderr);(out/(key+'-error.log')).write_text(r.stderr)
 (out/'PASS.json').write_text(json.dumps({'binary':str(binary),'sha256':hashlib.sha256(binary.read_bytes()).hexdigest(),'checks':['off byte shape','text/JSON framed','one process nonce','known host origin','tool errors','busy dialog','busy events','busy opening','encoded UTF8/escaping ceiling','oversize side effect warning','invalid startup config'],'pass':True},indent=2)+'\n');print('stdio output controls PASS',flush=True)
finally:
 for index,c in enumerate(clients):
  if c.p.poll()is None:c.p.kill();c.p.wait()
  (out/f'failed-client-{index}.json').write_text(json.dumps(c.rows,indent=2,ensure_ascii=True)+'\n')
  (out/f'failed-client-{index}-stderr.log').write_text(c.p.stderr.read())
