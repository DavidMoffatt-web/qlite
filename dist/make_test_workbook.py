"""Writes a test workbook that exercises what a spreadsheet preview has to get right.

    python make_test_workbook.py [out.xlsx]      (needs: pip install xlsxwriter)

Every formula is written with its cached result, as Excel saves it, so a previewer that
shows saved values (qlite does not recalculate) has something to show. Each sheet lists
what it tests in column A or its title row. The output is a sample: don't commit it.
"""

import datetime as dt
import random
import sys

import xlsxwriter

out = sys.argv[1] if len(sys.argv) > 1 else "qlite-test-workbook.xlsx"
wb = xlsxwriter.Workbook(out)
F = wb.add_format

title = F({"bold": True, "font_size": 16, "font_color": "#FFFFFF", "bg_color": "#1F4E79",
           "align": "center", "valign": "vcenter"})
head = F({"bold": True, "bg_color": "#D9E1F2", "border": 1})
label = F({"italic": True, "font_color": "#595959"})

# 1. Formatting: fonts, fills, borders, alignment, wrap, merged cells, long text.
ws = wb.add_worksheet("Formatting")
ws.set_column("A:A", 28)
ws.set_column("B:D", 22)
ws.merge_range("A1:D1", "Merged title across A1:D1 (white on blue, 16pt)", title)
ws.set_row(0, 30)
rows = [
    ("Bold", F({"bold": True})),
    ("Italic", F({"italic": True})),
    ("Underline", F({"underline": 1})),
    ("Strikethrough", F({"font_strikeout": True})),
    ("Red text", F({"font_color": "#C00000"})),
    ("Yellow fill", F({"bg_color": "#FFFF00"})),
    ("Green fill, white bold", F({"bg_color": "#00B050", "font_color": "#FFFFFF", "bold": True})),
    ("Thin border all round", F({"border": 1})),
    ("Thick bottom border", F({"bottom": 5})),
    ("Dashed border", F({"border": 3})),
    ("Double bottom border", F({"bottom": 6})),
    ("Courier New 11", F({"font_name": "Courier New", "font_size": 11})),
    ("Big 20pt", F({"font_size": 20})),
    ("Tiny 7pt", F({"font_size": 7})),
    ("Right aligned text", F({"align": "right"})),
    ("Centred text", F({"align": "center"})),
    ("Indented x2", F({"indent": 2})),
    ("Rotated 45 degrees", F({"rotation": 45})),
    ("Vertical top", F({"valign": "top"})),
]
ws.write("A2", "What the cell should look like", head)
ws.write("B2", "Sample", head)
for i, (name, fmt) in enumerate(rows, start=2):
    ws.write(i, 0, name, label)
    ws.write(i, 1, name, fmt)
r = len(rows) + 3
ws.write(r, 0, "Wrapped text (row is taller)", label)
ws.write(r, 1, "This cell wraps onto several lines because wrap text is on and the text is long.",
         F({"text_wrap": True, "valign": "top"}))
ws.set_row(r, 60)
r += 1
ws.write(r, 0, "Explicit line breaks", label)
ws.write(r, 1, "Line one\nLine two\nLine three", F({"text_wrap": True}))
ws.set_row(r, 48)
r += 1
ws.write(r, 0, "Long text, empty neighbours", label)
ws.write(r, 1, "This long text should spill across C and D because those cells are empty, as in Excel.")
r += 1
ws.write(r, 0, "Long text, neighbour filled", label)
ws.write(r, 1, "This long text should be cut off at the edge of B because C has a value.")
ws.write(r, 2, "C has a value")
r += 1
ws.write(r, 0, "Very long text (2,000 chars)", label)
ws.write(r, 1, ("Lorem ipsum dolor sit amet, consectetur adipiscing elit. " * 36)[:2000])
r += 1
ws.write(r, 0, "Unicode", label)
ws.write(r, 1, "Café, naïve, Zürich, Ελληνικά, 日本語, emoji 🙂")
r += 2
ws.merge_range(r, 0, r + 2, 0, "Merged A over 3 rows, centred", F({"align": "center", "valign": "vcenter",
                                                                    "border": 1, "bg_color": "#FCE4D6"}))
ws.merge_range(r, 1, r, 3, "Merged B:D in one row", F({"align": "center", "border": 1, "bg_color": "#E2EFDA"}))
ws.merge_range(r + 1, 1, r + 2, 3, "Merged 2x3 block, wrapped text inside the merged area",
               F({"align": "center", "valign": "vcenter", "text_wrap": True, "border": 1, "bg_color": "#DDEBF7"}))
r += 4
ws.write(r, 0, "Hyperlink", label)
ws.write_url(r, 1, "https://example.com", string="example.com")
r += 1
ws.write(r, 0, "Cell with a comment", label)
ws.write(r, 1, "Hover me in Excel")
ws.write_comment(r, 1, "A cell comment (note).")

# 2. Number and date formats, built in and custom. Column B is the raw value, C the format
#    code, D the formatted cell, E what Excel shows.
ws = wb.add_worksheet("Numbers & Dates")
ws.set_column("A:A", 30)
ws.set_column("B:B", 14)
ws.set_column("C:C", 34)
ws.set_column("D:E", 22)
for c, h in enumerate(["Case", "Raw value", "Format code", "Formatted cell", "Excel shows"]):
    ws.write(0, c, h, head)
ws.freeze_panes(1, 1)
day = dt.datetime(2026, 11, 30, 14, 35, 12)
cases = [
    ("General integer", 1234567, "General", "1234567"),
    ("General decimal", 3.14159265358979, "General", "3.141592654"),
    ("General huge", 1.23456789e15, "General", "1.23457E+15"),
    ("General tiny", 0.000012345, "General", "1.2345E-05"),
    ("Thousands", 1234567.891, "#,##0", "1,234,568"),
    ("Thousands 2dp", 1234567.891, "#,##0.00", "1,234,567.89"),
    ("Percent", 0.1234, "0%", "12%"),
    ("Percent 2dp", 0.1234, "0.00%", "12.34%"),
    ("Currency $", 1234.5, "$#,##0.00", "$1,234.50"),
    ("Currency negative red", -1234.5, "$#,##0.00;[Red]-$#,##0.00", "-$1,234.50 (red)"),
    ("Negative in brackets", -42, "#,##0;(#,##0)", "(42)"),
    ("Accounting", 1234.5, '_($* #,##0.00_);_($* (#,##0.00);_($* "-"??_);_(@_)', " $ 1,234.50 "),
    ("Accounting zero", 0, '_($* #,##0.00_);_($* (#,##0.00);_($* "-"??_);_(@_)', " $ - "),
    ("Euro suffix", 1234.5, '#,##0.00 "€"', "1,234.50 €"),
    ("Scientific", 123456, "0.00E+00", "1.23E+05"),
    ("Fraction", 1.75, "# ?/?", "1 3/4"),
    ("Leading zeros", 42, "00000", "00042"),
    ("Text suffix", 12, '0 "units"', "12 units"),
    ("Three sections", 0, '0.0;-0.0;"zero"', "zero"),
    ("Condition", 1500, '[>=1000]#,##0,"K";0', "2K"),
    ("Date short", day, "yyyy-mm-dd", "2026-11-30"),
    ("Date US", day, "m/d/yyyy", "11/30/2026"),
    ("Date long", day, "dddd, mmmm d, yyyy", "Monday, November 30, 2026"),
    ("Date dd-mmm-yy", day, "dd-mmm-yy", "30-Nov-26"),
    ("Date and time", day, "yyyy-mm-dd hh:mm:ss", "2026-11-30 14:35:12"),
    ("Time 12h", day, "h:mm AM/PM", "2:35 PM"),
    ("Elapsed hours", 1.5, "[h]:mm", "36:00"),
    ("Old date (1900-03-01)", dt.datetime(1900, 3, 1), "yyyy-mm-dd", "1900-03-01"),
    ("Text format @ on a number", "00123", "@", "00123"),
]
for i, (name, value, code, shows) in enumerate(cases, start=1):
    ws.write(i, 0, name, label)
    raw = value
    if isinstance(value, dt.datetime):
        ws.write_datetime(i, 1, value)  # no format: Excel shows the serial number
        ws.write_datetime(i, 3, value, F({"num_format": code}))
    else:
        ws.write(i, 1, raw)
        ws.write(i, 3, value, F({"num_format": code}))
    ws.write_string(i, 2, code)
    ws.write_string(i, 4, shows)
i = len(cases) + 1
ws.write(i, 0, "Boolean", label)
ws.write_boolean(i, 3, True)
ws.write_string(i, 4, "TRUE")
ws.write(i + 1, 0, "Blank but formatted", label)
ws.write_blank(i + 1, 3, None, F({"bg_color": "#FFFF00"}))
ws.write_string(i + 1, 4, "(empty yellow cell)")

# 3. Formulas with cached results. Excel saves the result next to the formula; qlite shows
#    the result, never the formula. One formula is saved with no result on purpose.
ws = wb.add_worksheet("Formulas")
ws.set_column("A:A", 30)
ws.set_column("B:B", 16)
ws.set_column("C:C", 40)
for c, h in enumerate(["Case", "Result", "Formula (as text)"]):
    ws.write(0, c, h, head)
ws.write_row(1, 4, ["Qty", "Price", "Item"], head)
data = [(3, 9.99, "Apple"), (5, 0.5, "Banana"), (2, 120.0, "Cherry crate"), (10, 1.25, "Date")]
for k, (q, p, n) in enumerate(data, start=2):
    ws.write_row(k, 4, [q, p, n])
money = F({"num_format": "$#,##0.00"})
pct = F({"num_format": "0.0%"})
datef = F({"num_format": "yyyy-mm-dd"})
total = sum(q * p for q, p, _ in data)
formulas = [
    ("SUM", "=SUM(E3:E6)", 20, None),
    ("SUMPRODUCT as money", "=SUMPRODUCT(E3:E6,F3:F6)", total, money),
    ("AVERAGE", "=AVERAGE(F3:F6)", sum(p for _, p, _ in data) / 4, F({"num_format": "0.000"})),
    ("Share of total as %", "=E3*F3/SUMPRODUCT(E3:E6,F3:F6)", 3 * 9.99 / total, pct),
    ("IF text result", '=IF(E3>2,"big","small")', "big", None),
    ("VLOOKUP", '=VLOOKUP(3,E3:G6,3,FALSE)', "Apple", None),
    ("Concatenate", '=G3&" x"&E3', "Apple x3", None),
    ("TEXT()", '=TEXT(F5,"$#,##0.00")', "$120.00", None),
    ("Date formula", "=DATE(2026,11,30)+7", dt.date(2026, 12, 7), datef),
    ("Boolean result", "=E3>E4", False, None),
    ("Divide by zero", "=1/0", "#DIV/0!", None),
    ("N/A", "=NA()", "#N/A", None),
    ("Cross-sheet ref", "='Numbers & Dates'!B2", 1234567, None),
    ("Rounded money", "=ROUND(F3*E3,1)", 30.0, money),
]
for k, (name, formula, value, fmt) in enumerate(formulas, start=1):
    ws.write(k, 0, name, label)
    if isinstance(value, dt.date):
        value = (value - dt.date(1899, 12, 30)).days
    ws.write_formula(k, 1, formula, fmt, value)
    ws.write_string(k, 2, formula)
k = len(formulas) + 1
ws.write(k, 0, "Array formula (sum of products)", label)
ws.write_array_formula(k, 1, k, 1, "{=SUM(E3:E6*F3:F6)}", money, total)
ws.write_string(k, 2, "{=SUM(E3:E6*F3:F6)}")
k += 1
ws.write(k, 0, "Formula saved without a result", label)
ws.write_formula(k, 1, "=E3+E4", None, "")  # empty cached value: Excel would show 8
ws.write_string(k, 2, "=E3+E4 (Excel shows 8 after recalculating)")

# 4. Layout: frozen panes, hidden rows and columns, column widths, row heights,
#    data that starts away from A1.
ws = wb.add_worksheet("Layout")
ws.freeze_panes(2, 1)
ws.write("A1", "Frozen: row 1-2 and column A stay put when scrolling", F({"bold": True}))
ws.write_row(1, 0, ["Row"] + [f"Col {c}" for c in "BCDEFGHIJKLMNOPQRSTUVWXYZ"], head)
ws.set_column("A:A", 8)
ws.set_column("B:B", 4)   # narrow
ws.set_column("C:C", 40)  # wide
ws.set_column("D:E", None, None, {"hidden": True})
for rr in range(2, 200):
    ws.write(rr, 0, rr + 1)
    for cc in range(1, 26):
        ws.write(rr, cc, f"R{rr + 1}C{cc + 1}")
for rr in (5, 6, 7):
    ws.set_row(rr, None, None, {"hidden": True})
ws.set_row(9, 40)
ws.write(9, 2, "Row 10 is 40pt tall")
ws.write(3, 2, "D and E are hidden; rows 6-8 are hidden; B is narrow, C is wide")
ws.set_row(3, None, F({"bold": True}))

ws = wb.add_worksheet("Starts at F10")
ws.write("F10", "Data starts at F10, everything above and left is empty", F({"bold": True}))
for rr in range(10, 20):
    ws.write_row(rr, 5, [rr - 9, (rr - 9) ** 2, f"item {rr - 9}"])

# 5. Big: 20,000 rows by 80 columns, past qlite's default caps (5,000 rows, 60 columns).
ws = wb.add_worksheet("Big 20k x 80")
ws.freeze_panes(1, 0)
ws.write_row(0, 0, [f"H{c + 1}" for c in range(80)], head)
rnd = random.Random(7)
d0 = dt.datetime(2020, 1, 1)
datef2 = F({"num_format": "yyyy-mm-dd"})
money2 = F({"num_format": "#,##0.00"})
for rr in range(1, 20001):
    ws.write_number(rr, 0, rr)
    ws.write_datetime(rr, 1, d0 + dt.timedelta(days=rr % 2000), datef2)
    ws.write_number(rr, 2, rnd.uniform(-1e5, 1e5), money2)
    ws.write_string(rr, 3, f"Customer {rnd.randint(1, 5000)}")
    for cc in range(4, 80):
        ws.write_number(rr, cc, rnd.randint(0, 999))
ws.write_string(20001, 0, "Last row (20,002)")

# 6. A hidden sheet and a very hidden one: Excel shows neither as a tab.
ws = wb.add_worksheet("Hidden sheet")
ws.write("A1", "This sheet is hidden in Excel")
ws.hide()
ws = wb.add_worksheet("Empty sheet")
ws.write("A1", None)

wb.worksheets()[0].activate()
wb.close()
print(out)
