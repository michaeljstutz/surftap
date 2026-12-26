import { loadAccess, lock, pause, resume, unlock } from '../src/access';
import { badgeFor, nextChange } from '../src/badge';
import { connectWebSocket } from '../src/channel';
import { Controller } from '../src/controller';
import { deleteKeyPair, loadKeyPair, loadOrCreateKeyPair } from '../src/keys';
import { collectMeta } from '../src/meta';
import { browserDispatch } from '../src/tools';
import {
  getHub,
  getRepairNeeded,
  getSession,
  setConnection,
  setHub,
  setPairing,
  setRepairNeeded,
  setRunning,
  type PopupMessage,
  type RunningCall,
} from '../src/state';

const RECONNECT_ALARM = 'reconnect';
const ACCESS_ALARM = 'access';

export default defineBackground(() => {
  // Keyed locally: call IDs restart with each connection.
  const running = new Map<number, RunningCall>();
  let nextRun = 0;

  async function refresh(): Promise<void> {
    const state = await loadAccess();
    const now = Date.now();
    const badge = badgeFor(state, running.size, now);
    await Promise.all([
      browser.action.setBadgeText({ text: badge.text }),
      browser.action.setBadgeBackgroundColor({ color: badge.color }),
      setRunning([...running.values()]),
    ]);
    const at = nextChange(state, now);
    await (at === undefined
      ? browser.alarms.clear(ACCESS_ALARM)
      : browser.alarms.create(ACCESS_ALARM, { when: at }));
  }

  const dispatch = browserDispatch(({ callId, tool, caller }) => {
    const key = nextRun++;
    running.set(key, { callId, tool, caller });
    void refresh();
    return () => {
      running.delete(key);
      void refresh();
    };
  });

  const controller = new Controller({
    connect: connectWebSocket,
    dispatch,
    collectMeta,
    loadOrCreateKeyPair,
    loadKeyPair,
    deleteKeyPair,
    getHub,
    setHub,
    getRepairNeeded,
    setRepairNeeded,
    getPairing: async () => (await getSession()).pairing,
    setPairing,
    setConnection,
    lock,
  });

  browser.runtime.onMessage.addListener((message: PopupMessage) => {
    switch (message.type) {
      case 'pair':
        void controller.pair(message.request);
        return;
      case 'cancel-pairing':
        controller.cancelPairing();
        return;
      case 'forget':
        return controller.forget();
      case 'retry':
        void controller.ensure();
        return;
      case 'unlock':
        return unlock(message.duration).then(refresh);
      case 'lock':
        return lock().then(refresh);
      case 'pause':
        return pause(message.option).then(refresh);
      case 'resume':
        return resume().then(refresh);
    }
  });

  // Unlock windows end when the browser starts (enforced through
  // storage.session); this clears the leftovers. A pause survives.
  browser.runtime.onStartup.addListener(() => void lock().then(refresh));

  // A backstop for sockets the browser closed while the worker slept.
  void browser.alarms.get(RECONNECT_ALARM).then((alarm) => {
    if (!alarm) {
      void browser.alarms.create(RECONNECT_ALARM, { periodInMinutes: 1 });
    }
  });
  browser.alarms.onAlarm.addListener((alarm) => {
    if (alarm.name === RECONNECT_ALARM) {
      void controller.ensure();
    }
    // The minute tick also keeps the badge countdown current.
    void refresh();
  });

  void controller.start();
  void refresh();
});
