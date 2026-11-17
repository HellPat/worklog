#import <AVFoundation/AVFoundation.h>
#import <AppKit/AppKit.h>
#import <objc/runtime.h>
#import <CoreAudio/CoreAudio.h>
#import <CoreAudio/AudioHardwareTapping.h>
#import <CoreAudio/CATapDescription.h>
#include <signal.h>

static OSStatus worklog_audio_ids(AudioObjectPropertySelector selector, NSMutableData **result) {
    AudioObjectPropertyAddress address = {selector, kAudioObjectPropertyScopeGlobal, kAudioObjectPropertyElementMain};
    UInt32 size = 0;
    OSStatus status = AudioObjectGetPropertyDataSize(kAudioObjectSystemObject, &address, 0, NULL, &size);
    if (status != noErr) return status;
    NSMutableData *data = [NSMutableData dataWithLength:size];
    if (size) status = AudioObjectGetPropertyData(kAudioObjectSystemObject, &address, 0, NULL, &size, data.mutableBytes);
    if (status == noErr) { data.length = size; *result = data; }
    return status;
}

int worklog_audio_bundle_is_excluded(const char *value) {
    @autoreleasepool {
        if (!value) return 0;
        NSString *bundle = [NSString stringWithUTF8String:value];
        return [bundle isEqualToString:@"com.spotify.client"] || [bundle hasPrefix:@"com.spotify.client."];
    }
}

// Applies only to this process's CPAL output taps. It never mutes Spotify's
// playback device or changes the microphone. Repeated calls are idempotent.
int worklog_exclude_spotify_audio(void) {
    @autoreleasepool {
        if (@available(macOS 14.2, *)) {
            NSMutableData *processData;
            OSStatus status = worklog_audio_ids(kAudioHardwarePropertyProcessObjectList, &processData);
            if (status != noErr) return status;
            NSMutableArray<NSNumber *> *excluded = [NSMutableArray array];
            NSMutableSet<NSString *> *bundles = [NSMutableSet setWithObject:@"com.spotify.client"];
            const AudioObjectID *processes = processData.bytes;
            for (NSUInteger i = 0; i < processData.length / sizeof(AudioObjectID); ++i) {
                AudioObjectPropertyAddress address = {kAudioProcessPropertyBundleID, kAudioObjectPropertyScopeGlobal, kAudioObjectPropertyElementMain};
                CFStringRef rawBundle = NULL;
                UInt32 size = sizeof(rawBundle);
                if (AudioObjectGetPropertyData(processes[i], &address, 0, NULL, &size, &rawBundle) != noErr) continue; // Process may have exited.
                NSString *bundle = CFBridgingRelease(rawBundle);
                if (worklog_audio_bundle_is_excluded(bundle.UTF8String)) {
                    [excluded addObject:@(processes[i])];
                    [bundles addObject:bundle];
                }
            }
            NSMutableData *tapData;
            status = worklog_audio_ids(kAudioHardwarePropertyTapList, &tapData);
            if (status != noErr) return status;
            const AudioObjectID *taps = tapData.bytes;
            NSString *prefix = [NSString stringWithFormat:@"cpal output recorder %d.", getpid()];
            NSUInteger found = 0;
            for (NSUInteger i = 0; i < tapData.length / sizeof(AudioObjectID); ++i) {
                AudioObjectPropertyAddress address = {kAudioTapPropertyDescription, kAudioObjectPropertyScopeGlobal, kAudioObjectPropertyElementMain};
                CFTypeRef raw = NULL;
                UInt32 size = sizeof(raw);
                status = AudioObjectGetPropertyData(taps[i], &address, 0, NULL, &size, &raw);
                if (status != noErr) continue; // Unrelated/private tap.
                CATapDescription *description = CFBridgingRelease(raw);
                if (![description.name hasPrefix:prefix]) continue;
                ++found;
                BOOL changed = !description.isExclusive || ![[NSSet setWithArray:description.processes ?: @[]] isEqualToSet:[NSSet setWithArray:excluded]];
                description.exclusive = YES;
                description.processes = excluded;
                if (@available(macOS 26.0, *)) {
                    // Bundle rules also exclude Spotify when it starts later or
                    // replaces an audio process during the recording.
                    changed |= ![[NSSet setWithArray:description.bundleIDs ?: @[]] isEqualToSet:bundles] || !description.isProcessRestoreEnabled;
                    description.bundleIDs = bundles.allObjects;
                    description.processRestoreEnabled = YES;
                }
                if (changed) {
                    const void *value = (__bridge const void *)description;
                    status = AudioObjectSetPropertyData(taps[i], &address, 0, NULL, sizeof(value), &value);
                    if (status != noErr) return status;
                    CFTypeRef verifiedRaw = NULL;
                    size = sizeof(verifiedRaw);
                    status = AudioObjectGetPropertyData(taps[i], &address, 0, NULL, &size, &verifiedRaw);
                    if (status != noErr) return status;
                    CATapDescription *verified = CFBridgingRelease(verifiedRaw);
                    if (!verified.isExclusive) return kAudioHardwareIllegalOperationError;
                    if (@available(macOS 26.0, *)) {
                        if (![bundles isSubsetOfSet:[NSSet setWithArray:verified.bundleIDs ?: @[]]]) return kAudioHardwareIllegalOperationError;
                    } else if (![[NSSet setWithArray:excluded] isSubsetOfSet:[NSSet setWithArray:verified.processes ?: @[]]]) {
                        return kAudioHardwareIllegalOperationError;
                    }
                    fprintf(stderr, "Worklog system audio: Spotify excluded (%lu audio processes)\n", (unsigned long)excluded.count);
                }
            }
            return found ? noErr : kAudioHardwareBadObjectError;
        }
        return kAudioHardwareUnsupportedOperationError;
    }
}

// Signal handlers only set a sig_atomic_t. The main-loop poll performs all I/O,
// stops capture, drains recognition and persists results before allowing exit.
static volatile sig_atomic_t worklog_shutdown_requested = 0;
static BOOL worklog_exit_allowed = NO;
static BOOL worklog_quit_requested = NO;
static void worklog_termination_signal(int number) {
    (void)number;
    worklog_shutdown_requested = 1;
}
int worklog_install_signals(void) {
    struct sigaction action = {0};
    action.sa_handler = worklog_termination_signal;
    sigemptyset(&action.sa_mask);
    return sigaction(SIGTERM, &action, NULL) || sigaction(SIGINT, &action, NULL);
}
static NSApplicationTerminateReply worklog_should_terminate(id delegate, SEL selector, NSApplication *app) {
    (void)delegate; (void)selector; (void)app;
    if (worklog_exit_allowed) return NSTerminateNow;
    worklog_quit_requested = YES;
    return NSTerminateCancel;
}
int worklog_install_quit_guard(void) {
    id delegate = NSApp.delegate;
    if (!delegate) return -1;
    // GPUI's own quit observers only get 200 ms. Defer termination before that
    // stage, without replacing any existing delegate method.
    return class_addMethod([delegate class], @selector(applicationShouldTerminate:),
                           (IMP)worklog_should_terminate, "q@:@") ? 0 : -1;
}
int worklog_should_shutdown(void) { return worklog_shutdown_requested != 0; }
int worklog_take_quit_request(void) {
    BOOL requested = worklog_quit_requested;
    worklog_quit_requested = NO;
    return requested;
}
void worklog_allow_exit(void) { worklog_exit_allowed = YES; }

// Run in the recording process, so the permission identity matches audio capture.
int worklog_microphone_permission(void) {
    @autoreleasepool {
        return (int)[AVCaptureDevice authorizationStatusForMediaType:AVMediaTypeAudio];
    }
}
void worklog_request_microphone_permission(void) {
    @autoreleasepool {
        [AVCaptureDevice requestAccessForMediaType:AVMediaTypeAudio completionHandler:^(BOOL granted) {
            // The UI polls authorizationStatus; no Rust pointer crosses this callback.
            (void)granted;
        }];
    }
}

#import <ServiceManagement/ServiceManagement.h>
#import <CoreGraphics/CoreGraphics.h>
int worklog_login_status(void) {
    @autoreleasepool { return (int)SMAppService.mainAppService.status; }
}
int worklog_set_login_item(int enabled) {
    @autoreleasepool {
        NSError *error = nil;
        BOOL ok = enabled ? [SMAppService.mainAppService registerAndReturnError:&error]
                          : [SMAppService.mainAppService unregisterAndReturnError:&error];
        return ok ? 0 : (int)(error.code ?: -1);
    }
}
void worklog_open_login_settings(void) { [SMAppService openSystemSettingsLoginItems]; }
double worklog_computer_idle_seconds(void) {
    return CGEventSourceSecondsSinceLastEventType(kCGEventSourceStateCombinedSessionState, kCGAnyInputEventType);
}

// Current account photo only. No permission prompt, network, or disk cache.
#import <Collaboration/Collaboration.h>
#include <unistd.h>
#include <stdlib.h>
#include <string.h>
unsigned char *worklog_account_photo(size_t *length) {
    *length = 0;
    @autoreleasepool {
        CBUserIdentity *user = [CBUserIdentity userIdentityWithPosixUID:getuid()
            authority:[CBIdentityAuthority defaultIdentityAuthority]];
        NSImage *image = user.image;
        if (!image) return NULL;
        NSBitmapImageRep *bitmap = [NSBitmapImageRep imageRepWithData:image.TIFFRepresentation];
        NSData *png = [bitmap representationUsingType:NSBitmapImageFileTypePNG properties:@{}];
        if (!png || png.length > 8 * 1024 * 1024) return NULL;
        unsigned char *bytes = malloc(png.length);
        if (!bytes) return NULL;
        memcpy(bytes, png.bytes, png.length);
        *length = png.length;
        return bytes;
    }
}
void worklog_free_account_photo(unsigned char *bytes) { free(bytes); }
