# Counts "/Type /Page" objects in a pdf (page counts of the synthetic fixtures; not for object-stream pdfs). Usage: python -I pages.py file.pdf...
import re,sys
for f in sys.argv[1:]:
    b=open(f,'rb').read()
    n=len(re.findall(rb'/Type\s*/Page(?![s\w])',b))
    c=re.search(rb'/Count\s+(\d+)',b)
    print(f.split('/')[-1], 'pages', n, 'count', c.group(1).decode() if c else '-')
