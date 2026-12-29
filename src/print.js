// Draws the pages it reads from standard input. With a path it saves them there as a PDF, and
// without one it opens the print dialog.
ObjC.import("AppKit");
ObjC.import("Quartz");

function run(args) {
  const input = $.NSFileHandle.fileHandleWithStandardInput.readDataToEndOfFile;
  const { title, w, h, pages } = JSON.parse(
    $.NSString.alloc.initWithDataEncoding(input, $.NSUTF8StringEncoding).js,
  );

  // Made once each: a sheet uses few, and making them takes longer than drawing.
  const colors = {};
  const color = (hex) =>
    (colors[hex] ??= $.NSColor.colorWithSRGBRedGreenBlueAlpha(
      ...[1, 3, 5].map((i) => parseInt(hex.slice(i, i + 2), 16) / 255),
      1,
    ));
  const looks = {};
  const look = ({ size, bold, italic, color: ink }) => {
    const key = [size, bold, italic, ink].join();
    if (looks[key]) return looks[key];
    let font = $.NSFont.monospacedDigitSystemFontOfSizeWeight(size, bold ? 0.3 : 0);
    if (italic) {
      font = $.NSFontManager.sharedFontManager.convertFontToHaveTrait(font, $.NSItalicFontMask);
    }
    const lines = $.NSMutableParagraphStyle.alloc.init;
    lines.lineBreakMode = $.NSLineBreakByTruncatingTail;
    const attributes = $({
      NSFont: font,
      NSColor: color(ink),
      NSParagraphStyle: lines,
    });
    return (looks[key] = { attributes, tall: font.ascender - font.descender });
  };

  const along = (points) => {
    const path = $.NSBezierPath.bezierPath;
    points.forEach(([x, y], i) => {
      if (i) path.lineToPoint($.NSMakePoint(x, y));
      else path.moveToPoint($.NSMakePoint(x, y));
    });
    return path;
  };

  const draw = {
    Area(item) {
      color(item.color).setFill;
      along(item.points).fill;
    },
    Fill(item) {
      color(item.color).setFill;
      $.NSRectFill($.NSMakeRect(item.x, item.y, item.w, item.h));
    },
    Text(item) {
      const { attributes, tall } = look(item);
      const text = $(item.text);
      // Placed by hand: AppKit's numbers for center and right depend on the Mac's processor, and
      // scripts are given the wrong ones.
      const left = Math.max(0, item.w - text.sizeWithAttributes(attributes).width);
      const x = item.x + left * { left: 0, center: 0.5, right: 1 }[item.align];
      const y = item.y + (item.h - tall) / 2;
      // Taller than the line, so that scripts with high letters aren't cut off.
      const at = $.NSMakeRect(x, y, item.x + item.w - x + 0.5, tall * 1.5);
      text.drawInRectWithAttributes(at, attributes);
    },
    Line(item) {
      const path = along(item.points);
      path.lineWidth = item.width;
      color(item.color).setStroke;
      path.stroke;
    },
  };

  const data = $.NSMutableData.data;
  const to = $.CGDataConsumerCreateWithCFData(data);
  const pdf = $.CGPDFContextCreate(to, $(), $({ Title: title }));
  $.NSGraphicsContext.setCurrentContext(
    $.NSGraphicsContext.graphicsContextWithCGContextFlipped(pdf, true),
  );
  for (const page of pages) {
    $.CGPDFContextBeginPage(pdf, $());
    $.CGContextTranslateCTM(pdf, 0, h);
    $.CGContextScaleCTM(pdf, 1, -1);
    for (const item of page) draw[item.is](item);
    $.CGPDFContextEndPage(pdf);
  }
  $.CGPDFContextClose(pdf);
  // A script can't tell the context how big pages are, so they get their size here.
  const made = $.PDFDocument.alloc.initWithData(data);
  for (let i = 0; i < pages.length; i++) {
    made.pageAtIndex(i).setBoundsForBox($.NSMakeRect(0, 0, w, h), $.kPDFDisplayBoxMediaBox);
  }

  if (args.length) {
    const why = $();
    if (!made.dataRepresentation.writeToFileOptionsError(args[0], $.NSDataWritingAtomic, why)) {
      throw new Error(why.localizedDescription.js);
    }
    return;
  }
  const app = $.NSApplication.sharedApplication;
  app.setActivationPolicy($.NSApplicationActivationPolicyAccessory);
  app.activateIgnoringOtherApps(true);
  const info = $.NSPrintInfo.sharedPrintInfo;
  info.orientation = w > h ? $.NSPaperOrientationLandscape : $.NSPaperOrientationPortrait;
  const job = made.printOperationForPrintInfoScalingModeAutoRotate(
    info,
    $.kPDFPrintPageScaleDownToFit,
    true,
  );
  job.jobTitle = title;
  job.runOperation;
}
