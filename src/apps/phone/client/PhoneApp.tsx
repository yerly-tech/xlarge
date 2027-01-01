import { Text, View, effect, lifecycle, platform, signal, type JSX } from "nsh";
import { Safe } from "phone-safe";
import { Connect } from "./Connect";
import { Server } from "./Server";
import type { Place } from "./address";
import type { Settings } from "./settings";
import { forgetPlace, keepPlace, lastPlace, settle } from "./kept";

/** Over the whole app while it is not in use: iOS takes its picture for the list
 *  of open apps then, and a customer's data is nobody's to see there. */
function Cover(props: { name: string }): JSX.Element {
  return (
    <If when={platform.os === "ios" && lifecycle() !== "active"}>
      <View testID="cover" class="absolute inset-0 items-center justify-center bg-background">
        <Text class="text-2xl font-semibold text-foreground">{props.name}</Text>
      </View>
    </If>
  );
}

/** Android draws no cover in time, and leaves a window that says so out. */
function secured(): void {
  effect(() => {
    // Each time the app comes or goes: the first may be before it has a window.
    lifecycle();
    if (platform.os === "android") void Safe.leaveOutOfRecents().catch(() => undefined);
  });
}

export function PhoneApp(props: { settings: Settings }): JSX.Element {
  const { own, ask } = props.settings.door;
  // Before anybody connects: what an app removed earlier left goes now.
  void settle();
  secured();
  const place = signal<Place | null>(own === undefined ? null : { origin: `https://${own}`, key: "" });
  const ready = signal(own !== undefined);
  if (own === undefined) {
    void lastPlace().then((last) => {
      place.set(last);
      ready.set(true);
    });
  }

  return (
    <View class="flex-1 bg-background">
      <If when={ready()}>
        <If
          when={place()}
          else={
            <Connect
              service={ask ?? ""}
              onPlace={(found) => {
                // Not kept on a phone with no room left: it asks again next time.
                void keepPlace(found).catch(() => undefined);
                place.set(found);
              }}
            />
          }
        >
          {(at) => (
            <Server
              place={at()}
              onLeave={
                own === undefined
                  ? () => {
                      void forgetPlace().catch(() => undefined);
                      place.set(null);
                    }
                  : undefined
              }
            />
          )}
        </If>
      </If>
      <Cover name={props.settings.name} />
    </View>
  );
}
