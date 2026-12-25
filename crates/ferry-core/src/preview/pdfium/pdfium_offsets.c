/* Prints the sizes, offsets and constants `ffi.rs` relies on, from PDFium's headers. Run it
 * when moving to another PDFium, on each system if a structure changed. The headers are in
 * `include/` of the archive `scripts/ferry.sh libs` (`ferry.ps1`) downloads:
 *
 *   cc -I include pdfium_offsets.c -o pdfium_offsets && ./pdfium_offsets
 *
 * It only covers structures and constants: compare the functions' declarations by eye. */
#include <stddef.h>
#include <stdio.h>

#include "fpdf_doc.h"
#include "fpdf_formfill.h"
#include "fpdf_save.h"
#include "fpdfview.h"

#define SIZE(t) printf("%-52s %zu\n", "sizeof " #t, sizeof(t))
#define OFF(t, f) printf("%-52s %zu\n", #t "." #f, offsetof(t, f))
#define VALUE(c) printf("%-52s %ld\n", #c, (long)(c))

int main(void) {
  SIZE(unsigned long);
  SIZE(FPDF_FILEACCESS);
  OFF(FPDF_FILEACCESS, m_FileLen);
  OFF(FPDF_FILEACCESS, m_GetBlock);
  OFF(FPDF_FILEACCESS, m_Param);
  SIZE(FPDF_FORMFILLINFO);
  OFF(FPDF_FORMFILLINFO, version);
  OFF(FPDF_FORMFILLINFO, Release);
  OFF(FPDF_FORMFILLINFO, xfa_disabled);
  OFF(FPDF_FORMFILLINFO, FFI_DoURIActionWithKeyboardModifier);
  OFF(FPDF_FILEWRITE, version);
  OFF(FPDF_FILEWRITE, WriteBlock);
  SIZE(FPDF_FILEWRITE);
  SIZE(FS_RECTF);
  OFF(FS_RECTF, left);
  OFF(FS_RECTF, top);
  OFF(FS_RECTF, right);
  OFF(FS_RECTF, bottom);
  SIZE(FS_SIZEF);
  OFF(FS_SIZEF, width);
  OFF(FS_SIZEF, height);
  VALUE(FPDF_ANNOT);
  VALUE(FPDF_REVERSE_BYTE_ORDER);
  VALUE(FPDFBitmap_BGRA);
  VALUE(FPDF_ERR_FILE);
  VALUE(FPDF_ERR_FORMAT);
  VALUE(FPDF_ERR_PASSWORD);
  VALUE(FPDF_ERR_SECURITY);
  VALUE(FPDF_ERR_PAGE);
  VALUE(FPDF_REMOVE_SECURITY);
  VALUE(PDFACTION_GOTO);
  VALUE(PDFACTION_URI);
  VALUE(FORMTYPE_NONE);
  return 0;
}
