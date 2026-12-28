"""Junta as licencas de tudo que vai dentro do Ruitano.exe em assets/licencas.txt. Rodar quando as dependencias mudarem:
python tools/licencas.py"""
import json, os, re, subprocess
raiz = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
m = json.loads(subprocess.run(['cargo', 'metadata', '--format-version', '1', '--filter-platform', 'x86_64-pc-windows-msvc'], cwd=raiz, capture_output=True, check=True).stdout)
pk = {p['id']: p for p in m['packages']}
nos = {n['id']: n for n in m['resolve']['nodes']}
vistos, fila = set(), [i for i in pk if pk[i]['name'] == 'nitido']
while fila:
    i = fila.pop()
    if i in vistos: continue
    vistos.add(i)
    fila += [d['pkg'] for d in nos[i]['deps'] if any(k['kind'] is None for k in d['dep_kinds'])]
textos, faltam = {}, []
for i in sorted(vistos, key=lambda i: pk[i]['name']):
    p = pk[i]
    if p['name'] == 'nitido': continue
    d = os.path.dirname(p['manifest_path'])
    nome = f"{p['name']} {p['version']} ({p['license']})"
    fs = [f for f in sorted(os.listdir(d)) if re.match(r'(LICEN[SC]E|COPYING|NOTICE|COPYRIGHT|UNLICENSE)', f, re.I) and os.path.isfile(os.path.join(d, f))]
    # as fontes trazem a licenca ao lado do arquivo da letra
    fontes = os.path.join(d, 'fonts')
    if 'font' in p['name'] and os.path.isdir(fontes): fs += [os.path.join('fonts', f) for f in sorted(os.listdir(fontes)) if f.endswith('.txt')]
    if not fs: faltam.append(nome + ', ' + (', '.join(p['authors']) or 'autores do projeto') + ', ' + (p['repository'] or ''))
    for f in fs:
        t = open(os.path.join(d, f), encoding='utf8', errors='replace').read().replace('\r\n', '\n').strip()
        # o mesmo texto com outra quebra de linha conta como um so
        textos.setdefault(re.sub(r'\s+', ' ', t), (t, []))[1].append(nome + (f' - {os.path.basename(f)}' if f.startswith('fonts') else ''))
risco = '=' * 78
s = ['RUITANO', '', open(os.path.join(raiz, 'LICENSE'), encoding='utf8').read().strip(), '', risco, '', 'Licenças dos componentes usados', '',
     'O RUITANO usa os projetos de código aberto abaixo. Obrigado a cada autor.',
     'O modelo DeepFilterNet3 (Hendrik Schröter) é distribuído sob MIT ou Apache-2.0.',
     'O VB-CABLE é da VB-Audio Software, tem licença própria e é instalado à parte.', '']
if faltam: s += ['Pacotes que não trazem o arquivo da licença (os textos MIT, Apache-2.0 e BSD-3-Clause estão abaixo):', *('  ' + f for f in faltam), '']
for t, nomes in sorted(textos.values(), key=lambda v: v[1][0]): s += [risco, *('  ' + n for n in dict.fromkeys(nomes)), risco, t, '']
open(os.path.join(raiz, 'assets', 'licencas.txt'), 'w', encoding='utf8', newline='\r\n').write('\n'.join(s))
print(len(vistos) - 1, 'pacotes,', len(textos), 'textos')
