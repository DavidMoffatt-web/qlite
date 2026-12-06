# 127-file Space-key benchmark, 2026-12-06

qlite 0.1.3 (dist\qlite.exe) vs QuickLook 4.5.0 vs PowerToys Peek 0.102.3290.0 (Ctrl+Space). 1 warm-up + 3 measured runs per file, one app at a time.
Time = key press until the preview stops changing (settle 1000 ms; the time reported is the last change). CPU = all cores. RAM = peak private bytes of the app's processes (qlite includes its Helper; Peek includes Peek.UI and its children, not the PowerToys runner).
A `*` marks a file where that app did not show a real preview (info card, error, blank or raw source); see the screenshot review.
qlite rows: run-20261206-0856. QuickLook rows: run-20261206-0913-quicklook (rerun after a Word proofing dialog broke the first QuickLook pass). Peek rows: run-20261206-0933-peek (cold Peek).

| File | Size | qlite time | qlite CPU | qlite RAM | QuickLook time | QuickLook CPU | QuickLook RAM | Peek time | Peek CPU | Peek RAM |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| archive-medium.zip | 5125 KB | 37 ms | 0 ms | 5 MB | 243 ms | 875 ms | 186 MB | 177 ms | 547 ms | 295 MB |
| archive-small.zip | 242 KB | 38 ms | 16 ms | 5 MB | 204 ms | 797 ms | 185 MB | 130 ms | 266 ms | 295 MB |
| big-rtf-body.msg | 1380 KB | 59 ms | 188 ms | 14 MB | 378 ms * | 906 ms | 219 MB | 114 ms * | 609 ms | 566 MB |
| big.pdf | 9102 KB | 58 ms | 31 ms | 14 MB | 805 ms | 1,469 ms | 396 MB | 942 ms | 1,547 ms | 556 MB |
| calendar-large.ics | 712 KB | 38 ms | 16 ms | 9 MB | 218 ms | 781 ms | 234 MB | 347 ms | 828 ms | 502 MB |
| calendar-medium.ics | 18 KB | 36 ms | 16 ms | 8 MB | 188 ms | 797 ms | 222 MB | 201 ms | 484 ms | 535 MB |
| calendar-small.ics | 0 KB | 34 ms | 16 ms | 8 MB | 190 ms | 828 ms | 222 MB | 170 ms | 484 ms | 534 MB |
| config-large.yaml | 2804 KB | 39 ms | 0 ms | 8 MB | 322 ms | 922 ms | 264 MB | 1,083 ms | 2,703 ms | 736 MB |
| config-medium.yaml | 182 KB | 37 ms | 16 ms | 8 MB | 189 ms | 844 ms | 227 MB | 246 ms | 734 ms | 782 MB |
| config-small.yaml | 1 KB | 55 ms | 0 ms | 8 MB | 190 ms | 766 ms | 225 MB | 206 ms | 625 ms | 712 MB |
| contacts-large.vcf | 681 KB | 52 ms | 31 ms | 10 MB | 228 ms | 844 ms | 240 MB | 314 ms | 781 ms | 689 MB |
| contacts-medium.vcf | 22 KB | 37 ms | 16 ms | 8 MB | 188 ms | 781 ms | 225 MB | 206 ms | 469 ms | 701 MB |
| contacts-small.vcf | 0 KB | 41 ms | 16 ms | 8 MB | 181 ms | 797 ms | 220 MB | 179 ms | 484 ms | 703 MB |
| data-large.json | 8204 KB | 41 ms | 16 ms | 8 MB | 486 ms | 1,078 ms | 331 MB | 1,103 ms * | 4,516 ms | 1,411 MB |
| data-large.xml | 7648 KB | 36 ms | 16 ms | 8 MB | 1,159 ms | 1,797 ms | 361 MB | 1,006 ms * | 4,156 ms | 1,466 MB |
| data-medium.json | 673 KB | 40 ms | 16 ms | 8 MB | 207 ms | 781 ms | 272 MB | 397 ms | 1,500 ms | 1,268 MB |
| data-medium.xml | 627 KB | 36 ms | 0 ms | 8 MB | 266 ms | 906 ms | 278 MB | 355 ms | 1,016 ms | 1,324 MB |
| data-small.json | 1 KB | 36 ms | 0 ms | 7 MB | 181 ms | 828 ms | 273 MB | 225 ms | 625 ms | 1,264 MB |
| data-small.xml | 1 KB | 53 ms | 0 ms | 8 MB | 172 ms | 797 ms | 271 MB | 210 ms | 625 ms | 1,309 MB |
| deck-medium.ppt | 2392 KB | 36 ms | 16 ms | 8 MB | 528 ms | 1,391 ms | 337 MB | 297 ms | 516 ms | 1,151 MB |
| deck-medium.pptx | 2151 KB | 33 ms | 0 ms | 8 MB | 503 ms | 1,250 ms | 338 MB | 251 ms | 516 ms | 1,149 MB |
| deck-small.ppt | 476 KB | 33 ms | 16 ms | 8 MB | 518 ms | 1,297 ms | 327 MB | 293 ms | 547 ms | 1,150 MB |
| deck-small.pptx | 243 KB | 41 ms | 16 ms | 8 MB | 435 ms | 1,234 ms | 325 MB | 229 ms | 469 ms | 1,151 MB |
| deck.ppt | 453 KB | 38 ms | 16 ms | 8 MB | 469 ms | 1,313 ms | 335 MB | 231 ms | 500 ms | 1,305 MB |
| dl-1.webp | 30 KB | 59 ms * | 16 ms | 8 MB | 190 ms | 859 ms | 312 MB | 88 ms | 391 ms | 1,150 MB |
| dl-2.webp | 59 KB | 41 ms * | 16 ms | 8 MB | 184 ms | 891 ms | 320 MB | 92 ms | 375 ms | 1,152 MB |
| dl-3.webp | 198 KB | 60 ms * | 0 ms | 8 MB | 213 ms | 938 ms | 338 MB | 122 ms | 406 ms | 1,161 MB |
| dl-3B_HEIC_SDR.heic | 4374 KB | 715 ms | 938 ms | 2,248 MB | 2,772 ms | 3,797 ms | 1,329 MB | 785 ms | 3,375 ms | 3,435 MB |
| dl-4.webp | 173 KB | 72 ms * | 16 ms | 8 MB | 189 ms | 922 ms | 353 MB | 109 ms | 406 ms | 1,235 MB |
| dl-5.webp | 81 KB | 70 ms * | 16 ms | 8 MB | 186 ms | 969 ms | 354 MB | 93 ms | 391 ms | 1,123 MB |
| dl-alterman_security.ppt | 814 KB | 48 ms | 16 ms | 8 MB | 515 ms | 1,281 ms | 363 MB | 228 ms | 500 ms | 1,129 MB |
| dl-alterman_security.pptx | 933 KB | 75 ms | 31 ms | 9 MB | 461 ms | 1,266 ms | 352 MB | 230 ms | 500 ms | 1,128 MB |
| dl-aptia.pptx | 389 KB | 88 ms | 31 ms | 15 MB | 477 ms | 1,344 ms | 351 MB | 228 ms | 516 ms | 1,135 MB |
| dl-attachment_msg_pdf.msg | 70 KB | 59 ms | 16 ms | 11 MB | 772 ms | 2,219 ms | 489 MB | 104 ms * | 406 ms | 1,126 MB |
| dl-Basic_Expense_Template_2011.xls | 2577 KB | 56 ms | 31 ms | 12 MB | 698 ms | 1,547 ms | 393 MB | 464 ms | 1,031 ms | 1,202 MB |
| dl-bricks.heif | 660 KB | 199 ms * | 109 ms | 12 MB | 0 ms * | 0 ms | 318 MB | 78 ms * | 484 ms | 1,125 MB |
| dl-ConditionalFormattingSamples.xls | 1370 KB | 51 ms | 31 ms | 10 MB | 685 ms | 1,344 ms | 361 MB | 470 ms | 938 ms | 1,140 MB |
| dl-ConditionalFormattingSamples.xlsx | 639 KB | 58 ms | 0 ms | 10 MB | 596 ms | 1,172 ms | 361 MB | 374 ms | 797 ms | 1,137 MB |
| dl-deep-data.xlsx | 942 KB | 45 ms * | 0 ms | 10 MB | 638 ms * | 1,844 ms | 450 MB | 2,874 ms * | 3,531 ms | 1,371 MB |
| dl-drawing.docx | 93 KB | 59 ms | 94 ms | 10 MB | 625 ms | 1,266 ms | 332 MB | 607 ms | 1,063 ms | 1,142 MB |
| dl-example_received_unicode.msg | 56 KB | 54 ms | 16 ms | 11 MB | 736 ms | 2,219 ms | 496 MB | 93 ms * | 391 ms | 1,127 MB |
| dl-GaiaTest.doc | 132 KB | 55 ms | 0 ms | 11 MB | 271 ms | 750 ms | 330 MB | 447 ms | 578 ms | 1,131 MB |
| dl-gallery3-1_webp_a.webp | 18 KB | 86 ms * | 16 ms | 11 MB | 171 ms | 625 ms | 319 MB | 91 ms | 375 ms | 1,130 MB |
| dl-gallery3-1_webp_ll.webp | 80 KB | 166 ms * | 16 ms | 11 MB | 162 ms | 563 ms | 321 MB | 75 ms | 375 ms | 1,130 MB |
| dl-iisd_report.ppt | 2156 KB | 42 ms | 16 ms | 11 MB | 498 ms | 969 ms | 345 MB | 225 ms | 484 ms | 1,132 MB |
| dl-KEY02.pptx | 2229 KB | 77 ms | 47 ms | 12 MB | 871 ms | 1,047 ms | 365 MB | 651 ms | 578 ms | 1,160 MB |
| dl-lots-of-recipients.msg | 2056 KB | 132 ms | 94 ms | 13 MB | 2,156 ms | 3,578 ms | 495 MB | 108 ms * | 406 ms | 1,131 MB |
| dl-o_kurs.doc | 198 KB | 47 ms | 16 ms | 10 MB | 390 ms | 781 ms | 333 MB | 406 ms | 625 ms | 1,138 MB |
| dl-picture.doc | 1414 KB | 82 ms | 31 ms | 11 MB | 287 ms | 750 ms | 331 MB | 433 ms | 625 ms | 1,135 MB |
| dl-picture.xlsx | 419 KB | 50 ms | 16 ms | 11 MB | 505 ms | 1,266 ms | 345 MB | 241 ms | 609 ms | 1,144 MB |
| dl-saut_page.docx | 2890 KB | - | - | - | 319 ms | 828 ms | 338 MB | 183 ms | 625 ms | 1,135 MB |
| dl-VariousPictures.docx | 101 KB | 62 ms | 16 ms | 11 MB | 325 ms | 813 ms | 344 MB | 460 ms | 547 ms | 1,134 MB |
| doc.docx | 1 KB | 35 ms | 0 ms | 10 MB | 380 ms | 750 ms | 336 MB | 462 ms | 531 ms | 1,135 MB |
| IMG_renamed.jpg | 57 KB | 180 ms | 156 ms | 369 MB | 296 ms | 1,047 ms | 1,290 MB | 147 ms | 797 ms | 1,488 MB |
| inline.eml | 78 KB | 179 ms | 156 ms | 369 MB | 691 ms * | 2,172 ms | 520 MB | 208 ms * | 594 ms | 1,194 MB |
| lib-large.rs | 4025 KB | 41 ms | 0 ms | 10 MB | 352 ms | 766 ms | 373 MB | 1,035 ms | 3,094 ms | 1,644 MB |
| lib-medium.rs | 267 KB | 41 ms | 16 ms | 10 MB | 202 ms | 563 ms | 341 MB | 311 ms | 813 ms | 1,578 MB |
| lib-small.rs | 2 KB | 45 ms | 0 ms | 10 MB | 183 ms | 547 ms | 339 MB | 214 ms | 578 ms | 1,524 MB |
| mail-large.eml | 1579 KB | 45 ms | 31 ms | 11 MB | 775 ms | 2,875 ms | 539 MB | 2,146 ms * | 1,750 ms | 1,268 MB |
| mail-medium.eml | 138 KB | 40 ms | 16 ms | 11 MB | 754 ms | 2,656 ms | 533 MB | 1,733 ms * | 1,250 ms | 1,271 MB |
| mail-small.eml | 1 KB | 43 ms | 0 ms | 11 MB | 695 ms | 2,469 ms | 507 MB | 1,726 ms * | 1,156 ms | 1,275 MB |
| mail.eml | 3 KB | 37 ms | 16 ms | 10 MB | 667 ms | 2,516 ms | 509 MB | 199 ms * | 891 ms | 1,231 MB |
| notes-large.txt | 30720 KB | 50 ms | 0 ms | 11 MB | 629 ms | 1,297 ms | 353 MB | 108 ms * | 734 ms | 1,259 MB |
| notes-medium.txt | 1024 KB | 36 ms | 16 ms | 11 MB | 226 ms | 844 ms | 319 MB | 2,060 ms | 1,828 ms | 1,313 MB |
| notes-small.txt | 4 KB | 38 ms | 0 ms | 11 MB | 192 ms | 844 ms | 316 MB | 1,700 ms | 1,141 ms | 1,311 MB |
| orders-large.csv | 102400 KB | 39 ms | 16 ms | 10 MB | 824 ms | 1,438 ms | 342 MB | 86 ms * | 313 ms | 1,266 MB |
| orders-large.tsv | 102400 KB | 40 ms | 16 ms | 10 MB | 727 ms | 1,422 ms | 336 MB | 86 ms * | 328 ms | 1,220 MB |
| orders-medium.csv | 5120 KB | 42 ms | 16 ms | 10 MB | 629 ms | 1,234 ms | 339 MB | 1,995 ms | 4,063 ms | 1,449 MB |
| orders-medium.tsv | 5120 KB | 42 ms | 16 ms | 10 MB | 569 ms | 1,234 ms | 339 MB | 1,912 ms | 3,391 ms | 1,160 MB |
| orders-small.csv | 20 KB | 43 ms | 0 ms | 10 MB | 610 ms | 1,234 ms | 332 MB | 206 ms | 594 ms | 1,043 MB |
| orders-small.tsv | 20 KB | 44 ms | 0 ms | 10 MB | 544 ms | 1,156 ms | 332 MB | 201 ms | 563 ms | 1,044 MB |
| page-large.html | 2366 KB | 44 ms * | 16 ms | 10 MB | 1,084 ms | 3,922 ms | 1,074 MB | 749 ms | 2,531 ms | 1,489 MB |
| page-medium.html | 187 KB | 41 ms * | 16 ms | 10 MB | 764 ms | 2,719 ms | 530 MB | 180 ms | 531 ms | 971 MB |
| page-small.html | 2 KB | 49 ms * | 0 ms | 10 MB | 774 ms | 2,578 ms | 486 MB | 101 ms | 359 ms | 942 MB |
| pdf.pdf | 1462 KB | 51 ms | 16 ms | 16 MB | 379 ms | 859 ms | 362 MB | 881 ms | 1,516 ms | 1,050 MB |
| photo-large.bmp | 187500 KB | 113 ms | 78 ms | 9 MB | 474 ms | 828 ms | 1,087 MB | 307 ms | 531 ms | 2,513 MB |
| photo-large.gif | 21717 KB | 231 ms | 203 ms | 9 MB | 656 ms | 953 ms | 768 MB | 453 ms | 719 ms | 3,152 MB |
| photo-large.jpg | 1704 KB | 72 ms | 63 ms | 9 MB | 434 ms | 688 ms | 929 MB | 142 ms | 359 ms | 2,391 MB |
| photo-large.png | 3856 KB | 120 ms | 94 ms | 9 MB | 559 ms | 922 ms | 1,107 MB | 162 ms | 375 ms | 2,419 MB |
| photo-medium.bmp | 23438 KB | 63 ms | 31 ms | 9 MB | 231 ms | 516 ms | 472 MB | 127 ms | 344 ms | 2,560 MB |
| photo-medium.gif | 2801 KB | 61 ms | 31 ms | 9 MB | 275 ms | 609 ms | 396 MB | 147 ms | 375 ms | 2,717 MB |
| photo-medium.jpg | 408 KB | 48 ms | 16 ms | 9 MB | 223 ms | 578 ms | 470 MB | 111 ms | 313 ms | 2,729 MB |
| photo-medium.png | 1096 KB | 65 ms | 31 ms | 9 MB | 262 ms | 797 ms | 476 MB | 147 ms | 313 ms | 1,745 MB |
| photo-small.bmp | 1875 KB | 41 ms | 16 ms | 7 MB | 209 ms | 625 ms | 346 MB | 123 ms | 328 ms | 1,763 MB |
| photo-small.gif | 234 KB | 40 ms | 16 ms | 7 MB | 204 ms | 484 ms | 341 MB | 85 ms | 313 ms | 1,774 MB |
| photo-small.jpg | 78 KB | 37 ms | 16 ms | 7 MB | 199 ms | 500 ms | 345 MB | 96 ms | 313 ms | 1,777 MB |
| photo-small.png | 244 KB | 38 ms | 16 ms | 7 MB | 196 ms | 547 ms | 349 MB | 94 ms | 313 ms | 1,779 MB |
| photo.heic | 57 KB | 210 ms | 156 ms | 369 MB | 424 ms | 641 ms | 553 MB | 179 ms | 1,125 ms | 1,433 MB |
| photo.jpg | 233 KB | 50 ms | 16 ms | 14 MB | 271 ms | 563 ms | 641 MB | 100 ms | 750 ms | 1,186 MB |
| photo.png | 75 KB | 60 ms | 31 ms | 14 MB | 275 ms | 641 ms | 538 MB | 121 ms | 672 ms | 1,260 MB |
| readme-large.md | 661 KB | 45 ms * | 0 ms | 5 MB | 967 ms | 3,328 ms | 847 MB | 390 ms | 1,297 ms | 1,415 MB |
| readme-medium.md | 53 KB | 39 ms | 31 ms | 6 MB | 813 ms | 2,391 ms | 573 MB | 107 ms | 406 ms | 1,350 MB |
| readme-small.md | 2 KB | 39 ms | 0 ms | 6 MB | 787 ms | 2,703 ms | 562 MB | 100 ms | 406 ms | 1,352 MB |
| report-medium.doc | 1069 KB | 52 ms | 31 ms | 7 MB | 886 ms | 1,063 ms | 366 MB | 572 ms | 969 ms | 1,239 MB |
| report-medium.docx | 998 KB | 42 ms | 31 ms | 7 MB | 948 ms | 1,141 ms | 355 MB | 894 ms | 969 ms | 1,224 MB |
| report-medium.odt | 990 KB | 53 ms | 16 ms | 8 MB | 817 ms | 1,141 ms | 353 MB | 952 ms | 938 ms | 1,224 MB |
| report-medium.pdf | 283 KB | 39 ms | 16 ms | 10 MB | 237 ms | 594 ms | 361 MB | 830 ms | 1,328 ms | 1,321 MB |
| report-medium.rtf | 10716 KB | 65 ms | 47 ms | 8 MB | 885 ms | 1,188 ms | 402 MB | 617 ms | 906 ms | 1,357 MB |
| report-small.doc | 32 KB | 37 ms | 16 ms | 7 MB | 315 ms | 656 ms | 333 MB | 169 ms | 484 ms | 1,323 MB |
| report-small.docx | 14 KB | 39 ms | 0 ms | 7 MB | 334 ms | 656 ms | 338 MB | 193 ms | 469 ms | 1,322 MB |
| report-small.odt | 7 KB | 39 ms | 0 ms | 7 MB | 333 ms | 828 ms | 352 MB | 453 ms | 484 ms | 1,287 MB |
| report-small.pdf | 35 KB | 41 ms | 16 ms | 10 MB | 209 ms | 578 ms | 357 MB | 801 ms | 1,094 ms | 1,263 MB |
| report-small.rtf | 58 KB | 41 ms | 0 ms | 8 MB | 218 ms | 516 ms | 335 MB | 481 ms | 500 ms | 1,258 MB |
| report.doc | 16 KB | 36 ms | 0 ms | 6 MB | 331 ms | 844 ms | 346 MB | 219 ms | 453 ms | 1,352 MB |
| report.rtf | 11 KB | 37 ms | 16 ms | 6 MB | 203 ms | 531 ms | 345 MB | 463 ms | 531 ms | 1,351 MB |
| rtf-body.msg | 32 KB | 36 ms | 0 ms | 8 MB | 423 ms * | 656 ms | 332 MB | 102 ms * | 344 ms | 1,253 MB |
| sales-medium.ods | 446 KB | 86 ms | 47 ms | 16 MB | 687 ms | 1,328 ms | 378 MB | 367 ms | 1,047 ms | 1,259 MB |
| sales-medium.xls | 1000 KB | 75 ms | 31 ms | 15 MB | 596 ms | 1,141 ms | 377 MB | 257 ms | 547 ms | 1,261 MB |
| sales-medium.xlsb | 295 KB | 40 ms | 31 ms | 12 MB | 532 ms | 1,125 ms | 358 MB | 249 ms | 547 ms | 1,244 MB |
| sales-medium.xlsx | 412 KB | 66 ms | 94 ms | 13 MB | 565 ms | 1,125 ms | 363 MB | 294 ms | 656 ms | 1,245 MB |
| sales-small.ods | 8 KB | 37 ms | 16 ms | 9 MB | 578 ms | 1,094 ms | 374 MB | 280 ms | 563 ms | 1,254 MB |
| sales-small.xls | 37 KB | 39 ms | 16 ms | 9 MB | 526 ms | 1,016 ms | 376 MB | 235 ms | 531 ms | 1,250 MB |
| sales-small.xlsb | 13 KB | 36 ms | 0 ms | 10 MB | 542 ms | 1,141 ms | 380 MB | 229 ms | 594 ms | 1,243 MB |
| sales-small.xlsx | 14 KB | 36 ms | 0 ms | 8 MB | 555 ms | 1,031 ms | 377 MB | 224 ms | 547 ms | 1,247 MB |
| scan-large.tif | 224869 KB | 130 ms | 109 ms | 13 MB | 372 ms | 1,031 ms | 429 MB | 271 ms | 500 ms | 3,230 MB |
| scan-medium.tif | 44882 KB | 124 ms | 94 ms | 13 MB | 377 ms | 953 ms | 430 MB | 169 ms | 406 ms | 2,265 MB |
| scan-small.tif | 3748 KB | 99 ms | 78 ms | 11 MB | 348 ms | 938 ms | 424 MB | 131 ms | 766 ms | 2,026 MB |
| script-large.py | 3087 KB | 35 ms | 0 ms | 8 MB | 349 ms | 875 ms | 390 MB | 1,229 ms | 3,859 ms | 2,298 MB |
| script-medium.py | 205 KB | 37 ms | 0 ms | 8 MB | 228 ms | 844 ms | 366 MB | 292 ms | 1,328 ms | 2,228 MB |
| script-small.py | 1 KB | 36 ms | 16 ms | 8 MB | 203 ms | 813 ms | 366 MB | 231 ms | 1,109 ms | 2,231 MB |
| server-large.log | 307200 KB | 39 ms | 16 ms | 8 MB | 535 ms | 1,156 ms | 400 MB | 118 ms * | 703 ms | 2,227 MB |
| server-medium.log | 20480 KB | 50 ms | 16 ms | 8 MB | 734 ms | 1,375 ms | 426 MB | 135 ms * | 703 ms | 2,097 MB |
| server-small.log | 64 KB | 35 ms | 16 ms | 8 MB | 221 ms | 859 ms | 368 MB | 233 ms | 969 ms | 2,176 MB |
| settings-large.ini | 187 KB | 35 ms | 0 ms | 8 MB | 227 ms | 922 ms | 368 MB | 263 ms | 1,188 ms | 2,234 MB |
| settings-medium.ini | 12 KB | 37 ms | 16 ms | 8 MB | 223 ms | 797 ms | 367 MB | 217 ms | 1,078 ms | 2,237 MB |
| settings-small.ini | 0 KB | 53 ms | 0 ms | 8 MB | 201 ms | 781 ms | 363 MB | 383 ms | 1,063 ms | 2,256 MB |
| SOURCES.txt | 4 KB | 37 ms | 0 ms | 8 MB | 204 ms | 828 ms | 369 MB | 1,525 ms | 1,313 ms | 2,145 MB |
