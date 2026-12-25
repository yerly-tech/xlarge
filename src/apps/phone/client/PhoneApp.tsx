import { View, signal, type JSX } from "nsh";
import { Connect } from "./Connect";
import { Server } from "./Server";
import type { Place } from "./address";
import type { Settings } from "./settings";
import { forgetPlace, keepPlace, lastPlace, settle } from "./vault";

export function PhoneApp(props: { settings: Settings }): JSX.Element {
  const { own, ask } = props.settings.door;
  // Before anybody connects: what an app removed earlier left goes now.
  void settle();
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
                void keepPlace(found);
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
                      void forgetPlace();
                      place.set(null);
                    }
                  : undefined
              }
            />
          )}
        </If>
      </If>
    </View>
  );
}
