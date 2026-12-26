/** The app's server screens on an address the test gives: the client a build
 *  ships takes no address without https. */

import { Text, View, host, mount, network, signal } from "nsh";
import { Server } from "../client/Server";
import { check } from "../client/check";
import { asker } from "../client/net";

mount(() => {
  const { origin, key, only } = (host.params ?? {}) as Record<string, string>;
  const place = { origin: origin ?? "", key: key ?? "" };
  if (only !== "check") return <Server place={place} onLeave={() => undefined} />;
  const said = signal("");
  void check(asker(() => network().online), place).then((found) =>
    said.set("place" in found ? `found ${found.place.origin}` : `refused ${found.refused}`),
  );
  return (
    <View>
      <Text>{said()}</Text>
    </View>
  );
});
