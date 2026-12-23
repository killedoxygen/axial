/* Apple's Java 6 header declared this; Java 7 and later hand out a CALayer instead. */
#ifdef __OBJC__
#import <Cocoa/Cocoa.h>
typedef struct { NSView *cocoaViewRef; } JAWT_MacOSXDrawingSurfaceInfo;
#endif
