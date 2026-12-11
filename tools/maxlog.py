#!/usr/bin/env python3
# Zona de log USB de MaxOS (A19 2c). Usado por ~/mkvdi.sh.
#   make ID SECT RUTA     crea RUTA de SECT sectores; cada uno empieza por
#                         "MAXOSLOG-v1 id=<ID> s=<n>" y el resto a ceros
#   locate ID SECT IMG    imprime el sector (dentro de IMG) donde empieza la zona;
#                         falla si no la encuentra o no es contigua
import sys

def hdr(i, n):
    return ("MAXOSLOG-v1 id=%s s=%06d" % (i, n)).encode()

def make(i, sect, path):
    with open(path, "wb") as f:
        for n in range(sect):
            f.write(hdr(i, n).ljust(512, b"\0"))

def locate(i, sect, img):
    with open(img, "rb") as f:
        data = f.read()
    h0 = hdr(i, 0) + b"\0"
    pos = data.find(h0)
    while pos != -1 and pos % 512 != 0:
        pos = data.find(h0, pos + 1)
    if pos == -1:
        sys.exit("maxlog: no encuentro la zona %s en %s" % (i, img))
    for n in range(sect):
        o = pos + n * 512
        if not data[o:o + 512].startswith(hdr(i, n) + b"\0"):
            sys.exit("maxlog: zona no contigua en el sector %d" % n)
    print(pos // 512)

if __name__ == "__main__":
    a = sys.argv
    if len(a) == 5 and a[1] == "make":
        make(a[2], int(a[3]), a[4])
    elif len(a) == 5 and a[1] == "locate":
        locate(a[2], int(a[3]), a[4])
    else:
        sys.exit("uso: maxlog.py make ID SECT RUTA | locate ID SECT IMG")
