"""Run against installed Ollama models. Only fixed public prompts."""
import time, json, urllib.request, subprocess, pathlib
root=pathlib.Path("target/v2")
root.mkdir(parents=True,exist_ok=True)
opener=urllib.request.build_opener(urllib.request.ProxyHandler({}))
def request(api,data):
    return opener.open(urllib.request.Request("http://127.0.0.1:11434/api/"+api,json.dumps(data).encode(),{"Content-Type":"application/json"}),timeout=180)
cases=[
("Ответь одним словом. Столица Франции?","париж"),
("У Маши три яблока. Она отдала два и купила ещё четыре. Напиши только цифру.","5"),
("Сколько букв в слове «голос»? Выведи только число.","5"),
('Верни только JSON без markdown. Поле tool должно содержать system, поле args должно содержать пустой объект.',{"tool":"system","args":{}}),
("Назови цвет мяча из моего предыдущего сообщения одним словом.","синий")]
def stats():
    ps=subprocess.check_output(["powershell","-NoProfile","-Command","(Get-Process ollama*,aurora-* -ErrorAction SilentlyContinue|Measure-Object WorkingSet64 -Sum).Sum;exit 0"]).strip()
    gpu=subprocess.check_output(["nvidia-smi","--query-gpu=memory.used","--format=csv,noheader,nounits"]).strip()
    return int(ps or 0),int(gpu)
with (root/"llm.jsonl").open("w",encoding="utf-8") as f:
    for m in ['qwen2.5:1.5b','qwen2.5:7b','qwen3.5:9b']:
        try:
            info=json.load(request("show",dict(model=m)))['details']
            for i,(prompt,expected) in enumerate(cases):
                messages=[] if i!=4 else [dict(role="user",content="Мой мяч синий."),dict(role="assistant",content="Поняла.")]
                start=time.perf_counter()
                text=""
                first=None
                with request("chat",dict(model=m,stream=True,think=False,options=dict(num_ctx=4096,num_predict=96,num_thread=6,temperature=0),messages=messages+[dict(role="user",content=prompt)])) as lines:
                    for line in lines:
                        d=json.loads(line)
                        text+=d["message"]["content"]
                        if text and first is None:first=time.perf_counter()-start
                elapsed=time.perf_counter()-start
                ram,gpu=stats()
                ok=text.strip(" .\n!").lower()==expected
                if isinstance(expected,dict):
                    try:ok=json.loads(text)==expected
                    except ValueError:ok=False
                print(json.dumps(dict(model=m,quant=info['quantization_level'],case=i,prompt=prompt,expected=expected,output=text,ok=ok,first_s=first,elapsed=elapsed,load_s=d.get('load_duration',0)/1e9,tps=d.get("eval_count",0)*1e9/max(1,d.get("eval_duration",1)),working_set_bytes=ram,global_gpu_mib=gpu),ensure_ascii=False),file=f,flush=True)
        except Exception as e: print(json.dumps(dict(model=m,error=str(e))),file=f,flush=True)
        finally:
            try:request("generate",dict(model=m,keep_alive=0)).close()
            except OSError:pass
