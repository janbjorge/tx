# /// script
# requires-python = ">=3.14"
# ///
import sys, os, json, shutil, subprocess, importlib.util, threading
from pathlib import Path
from concurrent.futures import ThreadPoolExecutor
from collections import Counter
sys.argv = sys.argv[:1] + sys.argv[1:]
cmd = sys.argv[1]
sp = importlib.util.spec_from_file_location('paper', '/tmp/txroadmap/framing/paper/paper.py'); p = importlib.util.module_from_spec(sp); sys.modules['paper'] = p; sp.loader.exec_module(p)
R = Path('/tmp/txroadmap/framing/retest')
p.SANDS = R / 'sandboxes'; p.CWD = R / 'cwd'; p.SANDS.mkdir(exist_ok=True); p.CWD.mkdir(exist_ok=True); (R / 'prompts').mkdir(exist_ok=True); (R / 'out').mkdir(exist_ok=True)
EX = (R / 'examples.txt').read_text()
def spec():
    return ("You write edit programs for tx, a transactional edit CLI. This is the reference for the notation.\n\n"
            + p.INTRO + p.help_part('A field is `NAME'.replace('`', p.BT), 'replace: put').rstrip('\n') + '\nAn empty value line is an empty line.\n\n'
            + p.BODY.rstrip('\n') + '\n\n' + EX + '\n' + p.TAIL)
ts, _, _ = p.task_list()
if cmd == 'specs':
    s = spec(); (R / 'N1-spec.md').write_text(s)
    for t in ts: (R / 'prompts' / f'{t}.N1.txt').write_text(s + '\n' + p.task_part(t))
    print('spec chars', len(s), 'tasks', len(ts))
elif cmd == 'exval':
    ws = '/tmp/txroadmap/framing/retest/exval'; shutil.rmtree(ws, ignore_errors=True); os.makedirs(ws + '/src')
    open(ws+'/pipeline.py','w').write('from parsers import x\n\ndef parse_kv_pairs(a):\n    return a\n')
    open(ws+'/parsers.py','w').write('x = 1\n'); open(ws+'/src/total.js','w').write('\n'.join(['//']*9+['function total(items) {','  a','  b','  c','  d','  e','}','tail'])+'\n')
    open(ws+'/build.sh','w').write('cmd=$cmd\n'); open(ws+'/src/config.js','w').write('const defaults = {};\n')
    progs = []; cur = []
    for ln in EX.split('\n'):
        if ln.startswith('Example'):
            if cur: progs.append('\n'.join(cur).strip('\n') + '\n')
            cur = []
        else: cur.append(ln)
    progs.append('\n'.join(cur).strip('\n') + '\n')
    env = {**os.environ, 'TX_ROOT': ws}
    for pr in progs:
        r = subprocess.run([p.TX, 'exec', '--intent', 'v'], input=pr, cwd=ws, env=env, capture_output=True, text=True); print(r.returncode, r.stdout[:300], r.stderr[:300])
    subprocess.run([p.TX, 'shutdown'], cwd=ws, env=env)
elif cmd == 'run':
    n = sys.argv[2]; f = R / 'out' / f'run{n}.jsonl'; f.touch(); lock = threading.Lock()
    done = {json.loads(l)['task'] for l in f.read_text().splitlines()}
    def w(t):
        if t in done: return
        r = p.call('N1', t, (R / 'prompts' / f'{t}.N1.txt').read_text())
        with lock:
            with f.open('a') as fh: fh.write(json.dumps(r) + '\n')
        print(t, r['cost'], r['subtype'], flush=True)
    with ThreadPoolExecutor(6) as ex: list(ex.map(w, ts))
    print('cost', sum(json.loads(l)['cost'] or 0 for l in f.read_text().splitlines()))
elif cmd == 'score':
    n = sys.argv[2]; rows = [json.loads(l) for l in (R / 'out' / f'run{n}.jsonl').read_text().splitlines()]
    def w(r):
        res = r.get('result'); pr = p.extract(res) if res else None
        s = dict(task=r['task'], cost=r['cost'], leaks=r['leaks'], nblocks=len(p.blocks(res)), prog=pr)
        if pr is None: s.update(v='LOUD', cls='no fenced block', msg='')
        else:
            k, det = p.run_real(r['task'], pr, f'N1r{n}')
            s.update(v='LOUD' if k == 'TXREFUSED' else k, msg=det, tx=k == 'TXREFUSED')
        return s
    with ThreadPoolExecutor(6) as ex: sc = list(ex.map(w, rows))
    (R / 'out' / f'score{n}.json').write_text(json.dumps(sc, indent=1))
    print(Counter(s['v'] for s in sc), 'cost', sum(s['cost'] or 0 for s in sc))
