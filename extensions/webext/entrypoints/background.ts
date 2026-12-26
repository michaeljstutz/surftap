import { connectWebSocket } from '../src/channel';
import { Controller } from '../src/controller';
import { deleteKeyPair, loadKeyPair, loadOrCreateKeyPair } from '../src/keys';
import { collectMeta } from '../src/meta';
import { dispatch } from '../src/tools';
import {
  getHub,
  getRepairNeeded,
  getSession,
  setConnection,
  setHub,
  setPairing,
  setRepairNeeded,
  type PopupMessage,
} from '../src/state';

const RECONNECT_ALARM = 'reconnect';

export default defineBackground(() => {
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
    }
  });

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
  });

  void controller.start();
});
