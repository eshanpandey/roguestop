"""A scripted stand-in for the model API: records every request, replies with the tool calls in script.json."""
import json,sys,os,time
from http.server import BaseHTTPRequestHandler,ThreadingHTTPServer
D=sys.argv[2]
class H(BaseHTTPRequestHandler):
    def log_message(self,*a):pass
    def do_HEAD(self): self.send_response(200);self.end_headers()
    do_GET=do_HEAD
    def do_POST(self):
        b=self.rfile.read(int(self.headers.get('content-length',0)))
        if self.headers.get('content-encoding')=='gzip':
            import gzip;b=gzip.decompress(b)
        r=json.loads(b or b'{}')
        n=len(os.listdir(D+'/req'))
        
        with open(f'{D}/req/{n:03}.json','w',encoding='utf-8') as out: json.dump({'path':self.path,'body':r},out)
        if 'count_tokens' in self.path: return self.send(200,'application/json',json.dumps({'input_tokens':10}))
        with open(D+'/script.json',encoding='utf-8') as fh: s=json.load(fh)
        msgs=r.get('messages',[])
        first=json.dumps(msgs[:1])
        sub='SUBTASK-MARK' in first and 'MAIN-MARK' not in first
        steps=s.get('sub' if sub else 'main',[])
        done=sum(1 for m in msgs if m['role']=='assistant' and any(c.get('type')=='tool_use' for c in m['content'] if isinstance(c,dict)))
        if not r.get('tools'): steps=[]
        content=[{'type':'thinking','thinking':'','signature':'c2ln'}] if r.get('tools') else []
        if done<len(steps):
            name,inp,*note=steps[done]
            say=note[0]['say'] if note and isinstance(note[0],dict) else None     # words shown to the user
            if say: content.append({'type':'text','text':say})
            elif note and isinstance(note[0],str): content=[{'type':'thinking','thinking':note[0],'signature':'c2ln'}]
            time.sleep(float(os.environ.get('SLOW','0')))
            content.append({'type':'tool_use','id':f'toolu_{n:03}_{done}','name':name,'input':inp});stop='tool_use'
        else:
            content.append({'type':'text','text':os.environ.get('FINAL','done')});stop='end_turn'
        msg={'id':f'msg_{n}','type':'message','role':'assistant','model':r.get('model','m'),'content':content,'stop_reason':stop,'stop_sequence':None,'usage':{'input_tokens':1,'output_tokens':1}}
        if not r.get('stream'): return self.send(200,'application/json',json.dumps(msg))
        ev=[('message_start',{'message':dict(msg,content=[],stop_reason=None)})]
        for i,c in enumerate(content):
            if c['type']=='text':
                ev+=[('content_block_start',{'index':i,'content_block':{'type':'text','text':''}}),('content_block_delta',{'index':i,'delta':{'type':'text_delta','text':c['text']}})]
            elif c['type']=='thinking':
                ev+=[('content_block_start',{'index':i,'content_block':{'type':'thinking','thinking':'','signature':''}}),('content_block_delta',{'index':i,'delta':{'type':'thinking_delta','thinking':c['thinking']}}),('content_block_delta',{'index':i,'delta':{'type':'signature_delta','signature':c['signature']}})]
            else:
                ev+=[('content_block_start',{'index':i,'content_block':dict(c,input={})}),('content_block_delta',{'index':i,'delta':{'type':'input_json_delta','partial_json':json.dumps(c['input'])}})]
            ev.append(('content_block_stop',{'index':i}))
        ev+=[('message_delta',{'delta':{'stop_reason':stop,'stop_sequence':None},'usage':{'output_tokens':1}}),('message_stop',{})]
        self.send(200,'text/event-stream',''.join(f'event: {t}\ndata: {json.dumps(dict(d,type=t))}\n\n' for t,d in ev))
    def send(self,c,t,s):
        s=s.encode();self.send_response(c);self.send_header('content-type',t);self.send_header('content-length',str(len(s)));self.end_headers();self.wfile.write(s)
ThreadingHTTPServer(('127.0.0.1',int(sys.argv[1])),H).serve_forever()
