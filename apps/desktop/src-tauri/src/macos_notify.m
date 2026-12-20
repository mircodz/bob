#import <AppKit/AppKit.h>
#import <Foundation/Foundation.h>
#import <UserNotifications/UserNotifications.h>
#include <stddef.h>

static BOOL bob_is_app_bundle(void) {
    NSBundle *bundle = [NSBundle mainBundle];
    if (bundle == nil) {
        return NO;
    }
    NSString *ident = [bundle bundleIdentifier];
    NSString *path = [bundle bundlePath];
    return ident != nil && ident.length > 0 && path != nil && [path hasSuffix:@".app"];
}

/*
 * When bob-desktop runs as a standalone binary (e.g. via `bob desktop` from
 * ~/.cargo/bin/bob-desktop outside a .app bundle), macOS has no Info.plist or
 * icon.icns to read and shows a blank generic Dock/Cmd+Tab icon unless we set
 * NSApp.applicationIconImage explicitly.
 */
void bob_macos_set_app_icon(const unsigned char *bytes, size_t len) {
    @autoreleasepool {
        if (bob_is_app_bundle() || bytes == NULL || len == 0) {
            return;
        }
        NSData *data = [NSData dataWithBytes:bytes length:len];
        NSImage *image = [[NSImage alloc] initWithData:data];
        if (image == nil) {
            return;
        }
        [image setSize:NSMakeSize(512.0, 512.0)];
        dispatch_async(dispatch_get_main_queue(), ^{
            NSApplication *app = [NSApplication sharedApplication];
            [app setApplicationIconImage:image];
            [[app dockTile] display];
        });
    }
}

@interface BobNotificationDelegate : NSObject <UNUserNotificationCenterDelegate>
@end

@implementation BobNotificationDelegate

- (void)userNotificationCenter:(UNUserNotificationCenter *)center
       willPresentNotification:(UNNotification *)notification
         withCompletionHandler:(void (^)(UNNotificationPresentationOptions options))completionHandler {
    (void)center;
    (void)notification;
    completionHandler(
        UNNotificationPresentationOptionBanner
        | UNNotificationPresentationOptionList
        | UNNotificationPresentationOptionSound
    );
}

- (void)userNotificationCenter:(UNUserNotificationCenter *)center
didReceiveNotificationResponse:(UNNotificationResponse *)response
         withCompletionHandler:(void (^)(void))completionHandler {
    (void)center;
    (void)response;
    dispatch_async(dispatch_get_main_queue(), ^{
        [NSApp activateIgnoringOtherApps:YES];
        for (NSWindow *win in [NSApp windows]) {
            if ([win isMiniaturized]) {
                [win deminiaturize:nil];
            }
            if ([win canBecomeMainWindow]) {
                [win makeKeyAndOrderFront:nil];
                break;
            }
        }
    });
    completionHandler();
}

@end

static BobNotificationDelegate *g_delegate = nil;

static void bob_ensure_delegate(UNUserNotificationCenter *center) {
    static dispatch_once_t onceToken;
    dispatch_once(&onceToken, ^{
        g_delegate = [[BobNotificationDelegate alloc] init];
        center.delegate = g_delegate;
    });
}

void bob_macos_init_notifications(void) {
    @autoreleasepool {
        if (!bob_is_app_bundle()) {
            return;
        }
        UNUserNotificationCenter *center = [UNUserNotificationCenter currentNotificationCenter];
        bob_ensure_delegate(center);
    }
}

/*
 * Returns:
 *   0 = fallback (not running inside a .app bundle)
 *   1 = not_determined
 *   2 = denied
 *   3 = authorized
 */
int bob_macos_notification_status(void) {
    @autoreleasepool {
        if (!bob_is_app_bundle()) {
            return 0;
        }
        UNUserNotificationCenter *center = [UNUserNotificationCenter currentNotificationCenter];
        bob_ensure_delegate(center);
        __block int result = 1;
        dispatch_semaphore_t sem = dispatch_semaphore_create(0);
        [center getNotificationSettingsWithCompletionHandler:^(UNNotificationSettings *settings) {
            switch (settings.authorizationStatus) {
                case UNAuthorizationStatusAuthorized:
                case UNAuthorizationStatusProvisional:
                    result = 3;
                    break;
                case UNAuthorizationStatusDenied:
                    result = 2;
                    break;
                case UNAuthorizationStatusNotDetermined:
                default:
                    result = 1;
                    break;
            }
            dispatch_semaphore_signal(sem);
        }];
        dispatch_semaphore_wait(sem, dispatch_time(DISPATCH_TIME_NOW, (int64_t)(500 * NSEC_PER_MSEC)));
        return result;
    }
}

/*
 * Returns 1 if scheduled via UNUserNotificationCenter, 0 if caller should use fallback.
 */
int bob_macos_send_notification(const char *title_c, const char *body_c, int play_sound) {
    @autoreleasepool {
        if (!bob_is_app_bundle()) {
            return 0;
        }
        NSString *title = title_c ? [NSString stringWithUTF8String:title_c] : @"bob";
        NSString *body = body_c ? [NSString stringWithUTF8String:body_c] : @"";
        if (title == nil) title = @"bob";
        if (body == nil) body = @"";

        UNUserNotificationCenter *center = [UNUserNotificationCenter currentNotificationCenter];
        bob_ensure_delegate(center);

        UNAuthorizationOptions opts = UNAuthorizationOptionAlert | UNAuthorizationOptionSound;
        [center requestAuthorizationWithOptions:opts completionHandler:^(BOOL granted, NSError *error) {
            (void)error;
            if (!granted) {
                return;
            }
            UNMutableNotificationContent *content = [[UNMutableNotificationContent alloc] init];
            content.title = title;
            content.body = body;
            if (play_sound) {
                content.sound = [UNNotificationSound defaultSound];
            }
            NSString *reqId = [[NSUUID UUID] UUIDString];
            UNNotificationRequest *request =
                [UNNotificationRequest requestWithIdentifier:reqId content:content trigger:nil];
            [center addNotificationRequest:request withCompletionHandler:nil];
        }];
        return 1;
    }
}
