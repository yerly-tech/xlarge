/** The first screen of a build that asks which server a person works on. */

import { Scroll, Text, View, announce, network, safeArea, signal, type JSX } from "nsh";
import { readAddress, readKey, type Place } from "./address";
import { check } from "./check";
import { asker } from "./net";
import { Action, Box } from "./parts";
import { say, type Word } from "./words";

type Way = "ask" | "account" | "own";

export function Connect(props: { service: string; onPlace: (place: Place) => void }): JSX.Element {
  const way = signal<Way>("ask");
  const address = signal("");
  const key = signal("");
  const wrong = signal<Word | null>(null);
  const checking = signal(false);
  const ask = asker(() => network().online);

  const refuse = (word: Word): void => {
    wrong.set(word);
    announce(say(word));
  };

  const go = async (): Promise<void> => {
    if (checking()) return;
    wrong.set(null);
    const workspace = readKey(key());
    if (way() === "own") {
      const at = readAddress(address());
      if ("refused" in at) {
        return refuse(at.refused === "address" ? "fault.address_shape" : "fault.https");
      }
      if (workspace === null) return refuse("fault.key_shape");
      return look({ origin: at.origin, key: workspace });
    }
    if (workspace === null) return refuse("fault.key_shape");
    return look({
      origin: `https://${workspace.replaceAll("_", "-")}.${props.service}`,
      key: workspace,
    });
  };

  const look = async (place: Place): Promise<void> => {
    checking.set(true);
    try {
      const found = await check(ask, place);
      if ("place" in found) props.onPlace(found.place);
      // The service answers at every name under its own host, so there a
      // stranger's name is a wrong key and never a wrong address.
      else refuse(`fault.${way() === "account" && found.refused === "address" ? "key" : found.refused}`);
    } finally {
      checking.set(false);
    }
  };

  const choose = (next: Way): void => {
    wrong.set(null);
    way.set(next);
  };

  return (
    <Scroll
      testID="connect"
      class="flex-1 bg-background"
      contentClass="grow justify-center gap-4 p-4"
      keyboardShouldPersistTaps="handled"
      style={{ paddingTop: safeArea().top, paddingBottom: safeArea().bottom }}
    >
      <Text role="header" class="text-2xl font-semibold text-foreground">
        {say("connect.title")}
      </Text>
      <If
        when={way() === "ask"}
        else={
          <View class="gap-4">
            <If when={way() === "own"}>
              <Box
                testID="address"
                label={say("connect.address")}
                example={say("connect.address.example")}
                url
                value={address()}
                onChange={(value) => address.set(value)}
              />
            </If>
            <Box
              testID="key"
              label={say("connect.key")}
              example={say("connect.key.example")}
              value={key()}
              onChange={(value) => key.set(value)}
              onSubmit={() => void go()}
            />
            <Text class="text-sm text-muted-foreground">{say("connect.key.help")}</Text>
            <If when={wrong()}>
              {(word) => (
                <Text
                  testID="refused"
                  role="alert"
                  accessibilityLiveRegion="assertive"
                  class="text-sm text-destructive"
                >
                  {say(word())}
                </Text>
              )}
            </If>
            <Action
              testID="go"
              label={checking() ? say("connect.checking") : say("connect.go")}
              disabled={checking()}
              onPress={() => void go()}
            />
            <Action
              testID="back"
              quiet
              label={say("action.back")}
              disabled={checking()}
              onPress={() => choose("ask")}
            />
          </View>
        }
      >
        <View class="gap-3">
          <Action
            testID="account"
            label={say("connect.account")}
            hint={say("connect.account.hint")}
            onPress={() => choose("account")}
          />
          <Action
            testID="own"
            quiet
            label={say("connect.own")}
            hint={say("connect.own.hint")}
            onPress={() => choose("own")}
          />
        </View>
      </If>
    </Scroll>
  );
}
