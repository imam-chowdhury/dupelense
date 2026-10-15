param([string]$Root)
# Real-world test documents: PDFs printed by Microsoft Edge (embedded subset fonts), Word files, text; some are versions of each other.
$ErrorActionPreference = "Stop"
$edge = "C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe"
if (-not (Test-Path $edge)) { $edge = "C:\Program Files\Microsoft\Edge\Application\msedge.exe" }
if (-not (Test-Path $edge)) { throw "Microsoft Edge not found" }
New-Item -ItemType Directory -Force $Root | Out-Null
$py = @"
import os, sys, random, zipfile
root = sys.argv[1]
vocab = ('agreement party shall obligation payment delivery schedule termination liability notice confidential data service software license warranty '
         'customer supplier invoice amount interest breach remedy governing court jurisdiction amendment waiver assignment insurance audit report '
         'quality standard specification milestone acceptance invoice currency tax duty resource project manager deliverable review approval').split()
def para(rng, n):
    w = [rng.choice(vocab) for _ in range(n)]
    return ' '.join(w).capitalize() + '.'
def doc(seed, paras=14, words=40):
    rng = random.Random(seed)
    return [para(rng, words) for _ in range(paras)]
a = doc(1)
a2 = list(a); a2[3] = 'This clause was rewritten completely during the legal review and no longer says what it said before.'; a2[9] = a2[9] + ' An additional sentence was added at the end of this paragraph by the reviewer.'
b = doc(2)
bangla = ['আমাদের দেশের নাম বাংলাদেশ এবং এর রাজধানী ঢাকা শহর নদী মাতৃক দেশ ' * 3 for _ in range(10)]
def html(paras, title, page='A4'):
    body = ''.join('<p>%s</p>' % p for p in paras)
    return '<!doctype html><html><head><meta charset="utf-8"><title>%s</title><style>@page{size:%s;margin:20mm} body{font-family:Arial,Helvetica,sans-serif;font-size:12pt;line-height:1.4}</style></head><body><h1>%s</h1>%s</body></html>' % (title, page, title, body)
def write(name, text, enc='utf-8'):
    p = os.path.join(root, 'src', name); os.makedirs(os.path.dirname(p), exist_ok=True); open(p, 'w', encoding=enc).write(text)
write('contract.html', html(a, 'Service agreement'))
write('contract_letter.html', html(a, 'Service agreement', 'Letter'))
write('contract_v2.html', html(a2, 'Service agreement'))
write('report.html', html(b, 'Quarterly report'))
write('bangla.html', html(bangla, 'বাংলাদেশ'))
write('bangla_letter.html', html(bangla, 'বাংলাদেশ', 'Letter'))
open(os.path.join(root, 'contract.txt'), 'w', encoding='utf-8').write('Service agreement\n\n' + '\n\n'.join(a))
def docx(path, paras):
    body = ''.join('<w:p><w:r><w:t xml:space="preserve">%s</w:t></w:r></w:p>' % p.replace('&', '&amp;') for p in paras)
    xml = '<?xml version="1.0" encoding="UTF-8"?><w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body>%s</w:body></w:document>' % body
    with zipfile.ZipFile(path, 'w', zipfile.ZIP_DEFLATED) as z:
        z.writestr('[Content_Types].xml', '<?xml version="1.0"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="xml" ContentType="application/xml"/></Types>')
        z.writestr('word/document.xml', xml)
os.makedirs(os.path.join(root, 'Drafts'), exist_ok=True)
docx(os.path.join(root, 'Drafts', 'contract final.docx'), ['Service agreement'] + a)
docx(os.path.join(root, 'Drafts', 'report.docx'), ['Quarterly report'] + b)
open(os.path.join(root, 'Drafts', 'note.txt'), 'w').write('buy milk and call the bank about the card')
open(os.path.join(root, 'Drafts', 'old.doc'), 'wb').write(bytes([0xD0, 0xCF, 0x11, 0xE0]) + b'legacy')
open(os.path.join(root, 'broken.pdf'), 'wb').write(b'%PDF-1.4\n1 0 obj\n<< /Type /Catalog >>\nendobj\ntrailer << /Root 1 0 R >>\n')
"@
Set-Content "$env:TEMP\make-docs.py" $py -Encoding utf8
python "$env:TEMP\make-docs.py" $Root
$prof = "$env:TEMP\edge-pdf-profile"
foreach ($n in @(@("contract", "contract.pdf"), @("contract_letter", "contract (Letter).pdf"), @("contract_v2", "contract_v2.pdf"), @("report", "report.pdf"), @("bangla", "bangla.pdf"), @("bangla_letter", "bangla (Letter).pdf"))) {
    $src = "file:///" + ("$Root\src\$($n[0]).html" -replace '\\', '/')
    $dst = "$Root\" + $n[1]
    Start-Process -FilePath $edge -ArgumentList "--headless=new", "--disable-gpu", "--no-pdf-header-footer", "--user-data-dir=`"$prof`"", "--print-to-pdf=`"$dst`"", "`"$src`"" -Wait -WindowStyle Hidden
    if (-not (Test-Path $dst)) { throw "Edge did not create $dst" }
}
Get-ChildItem $Root -Recurse -File | Where-Object { $_.FullName -notlike "*\src\*" } | Select-Object @{n="File";e={$_.FullName.Substring($Root.Length + 1)}}, Length | Format-Table -AutoSize | Out-String
