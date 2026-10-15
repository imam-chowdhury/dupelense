"""Generate a document set for timing the text-matching stage.
500 document families (Word file, plain-text copy, edited Word file), 400 unrelated notes and ~100 PDFs printed by Edge
(copies with different trailing bytes). Usage: gen-docs-bench.py <root> <edge-pdf-dir>"""
import os, random, sys, zipfile, glob, json
root, pdfdir = sys.argv[1], sys.argv[2]
rng = random.Random(42)
vocab = [f"word{i}" for i in range(4000)]
def text(n):
    return [rng.choice(vocab) for _ in range(n)]
def docx(path, paras):
    body = ''.join('<w:p><w:r><w:t xml:space="preserve">%s</w:t></w:r></w:p>' % p for p in paras)
    xml = '<?xml version="1.0"?><w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body>%s</w:body></w:document>' % body
    with zipfile.ZipFile(path, 'w', zipfile.ZIP_DEFLATED) as z:
        z.writestr('word/document.xml', xml)
os.makedirs(root, exist_ok=True)
fam = 0
for f in range(500):
    d = os.path.join(root, f'f{f % 25:02d}'); os.makedirs(d, exist_ok=True)
    w = text(rng.randint(150, 900))
    paras = [' '.join(w[i:i + 40]) for i in range(0, len(w), 40)]
    docx(os.path.join(d, f'doc{f}.docx'), paras)
    open(os.path.join(d, f'doc{f} copy.txt'), 'w').write('\n\n'.join(paras))
    e = list(w)
    for i in rng.sample(range(len(e)), max(2, len(e) // 25)):
        e[i] = 'edited%d' % i
    ep = [' '.join(e[i:i + 40]) for i in range(0, len(e), 40)]
    docx(os.path.join(d, f'doc{f}_edited.docx'), ep)
for n in range(400):
    d = os.path.join(root, f'n{n % 10}'); os.makedirs(d, exist_ok=True)
    open(os.path.join(d, f'note{n}.txt'), 'w').write(' '.join(text(rng.randint(40, 600))))
pdfs = sorted(glob.glob(os.path.join(pdfdir, '*.pdf')))
pdfs = [p for p in pdfs if 'broken' not in p]
k = 0
for p in pdfs:
    data = open(p, 'rb').read()
    for v in range(17):
        d = os.path.join(root, 'pdf'); os.makedirs(d, exist_ok=True)
        open(os.path.join(d, f'{os.path.splitext(os.path.basename(p))[0]}-{v}.pdf'), 'wb').write(data + b'\n%% padding %d\n' % v)
        k += 1
total = sum(len(fs) for _, _, fs in os.walk(root))
print(json.dumps({'files': total, 'pdfs': k}))
