/** One server's screens: a stack of what it sent, with one notice over it. */

import { Scroll, Text, View, cleanup, keyboardFrame, network, safeArea, type JSX } from "nsh";
import { NavPage, NavStack } from "nsh/base";
import { A2uiSurface } from "a2ui-nsh";
import type { Place } from "./address";
import { Door } from "./door";
import { unresolved, vault } from "./kept";
import { asker } from "./net";
import { Action, BarAction, NoticeBar, ServerBar } from "./parts";
import { createShell } from "./shell";
import { language, say } from "./words";

export function Server(props: {
  place: Place;
  /** Absent in a build that has one server. */
  onLeave?: () => void;
}): JSX.Element {
  const place = props.place;
  const shell = createShell(
    new Door(place, asker(() => network().online), vault, language),
    unresolved,
  );
  cleanup(() => shell.dispose());
  void shell.start();

  const out = async (): Promise<void> => {
    await shell.signOut();
    await shell.start();
  };
  const leave = async (): Promise<void> => {
    await shell.signOut();
    props.onLeave?.();
  };

  const side = (): JSX.Element => (
    <View class="flex-row gap-2">
      <If when={shell.signedIn()}>
        <BarAction testID="sign-out" label={say("bar.sign_out")} onPress={() => void out()} />
      </If>
      <If when={!shell.signedIn() && props.onLeave !== undefined}>
        <BarAction testID="change" label={say("bar.change")} onPress={() => void leave()} />
      </If>
    </View>
  );

  // On every page and not only where a password is asked for: which page asks
  // for one is the server's to say.
  const frame = (): JSX.Element => (
    <View>
      <ServerBar host={new URL(place.origin).host} />
      <NoticeBar notice={shell.notice()} onDismiss={() => shell.dismiss()} />
    </View>
  );

  return (
    <If
      when={shell.nav.routes().length > 0}
      else={
        <View
          class="flex-1 bg-background"
          style={{ paddingTop: safeArea().top, paddingBottom: safeArea().bottom }}
        >
          {frame()}
          <View class="flex-1 items-center justify-center gap-4 p-4">
            <If when={shell.busy()}>
              <Text testID="loading" class="text-base text-muted-foreground">
                {say("screen.loading")}
              </Text>
            </If>
            <If when={!shell.busy() && !shell.signedIn() && !shell.locked()}>
              <Text testID="out" class="text-center text-base text-muted-foreground">
                {say("screen.out")}
              </Text>
            </If>
            <If when={shell.locked()}>
              <Action testID="anew" quiet label={say("safe.anew")} onPress={() => void shell.anew()} />
            </If>
            <If when={!shell.busy() && props.onLeave !== undefined}>
              <Action testID="change" quiet label={say("bar.change")} onPress={() => void leave()} />
            </If>
          </View>
        </View>
      }
    >
      <NavStack testID="screens" class="flex-1" state={shell.nav} onChange={() => shell.swept()}>
        {(page, index) => (
          <NavPage
            title={place.key === "" ? "" : place.key}
            headerBackTitle={say("action.back")}
            headerClass="bg-card text-foreground tint-primary"
            headerRight={side()}
            // The pages under a sign-in are whoever's session has ended.
            headerBackVisible={!page.atTheDoor || index() === 0}
            popOnBack={!page.atTheDoor || index() === 0}
            popOnSwipe={!page.atTheDoor || index() === 0}
            class="flex-1 bg-background"
          >
            {frame()}
            <Scroll
              testID={`scroll:${page.name}`}
              class="flex-1"
              contentClass="gap-4 p-4"
              keyboardShouldPersistTaps="handled"
              style={{ paddingBottom: Math.max(safeArea().bottom, keyboardFrame().height) }}
              scrollEventThrottle={100}
              onScroll={(event) => {
                // A failed page waits for its own button.
                if (shell.notice() === null && page.near(event)) void shell.more();
              }}
            >
              <A2uiSurface store={page.surface} registry={page.registry} />
              <If when={page.looking() !== null}>
                <Text class="px-3 py-2 text-sm text-muted-foreground">{say("action.looking")}</Text>
              </If>
              <If when={page.hasMore() && page.looking() === null}>
                <Action
                  testID="more"
                  quiet
                  label={say("action.more")}
                  disabled={shell.busy()}
                  onPress={() => void shell.more()}
                />
              </If>
            </Scroll>
          </NavPage>
        )}
      </NavStack>
    </If>
  );
}
