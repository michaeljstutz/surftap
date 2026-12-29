import {
  AccessDenied,
  importPolicy,
  loadAccess,
  lock,
  pause,
  resume,
  setCapability,
  setFolderProtected,
  setLimited,
  setLimitFolder,
  setRootOverride,
  resetRootOverrides,
  unlock,
} from '../src/access';
import { badgeFor, nextChange } from '../src/badge';
import { connectWebSocket } from '../src/channel';
import { ToolError } from '../src/errors';
import { Controller } from '../src/controller';
import { deleteKeyPair, loadKeyPair, loadOrCreateKeyPair } from '../src/keys';
import { collectMeta } from '../src/meta';
import { Prompts, type PromptInfo } from '../src/prompts';
import { browserAccess, browserDispatch } from '../src/tools';
import {
  getHub,
  getRepairNeeded,
  getSession,
  setConnection,
  setHub,
  setPairing,
  setPrompts,
  setRepairNeeded,
  setRunning,
  type PopupMessage,
  type RunningCall,
} from '../src/state';

const RECONNECT_ALARM = 'reconnect';
const ACCESS_ALARM = 'access';
const PROMPT_NOTIFICATION = 'approvals';

export default defineBackground(() => {
  // Keyed locally: call IDs restart with each connection.
  const running = new Map<number, RunningCall>();
  let nextRun = 0;

  async function refresh(): Promise<void> {
    const state = await loadAccess();
    const now = Date.now();
    const badge = badgeFor(state, running.size, now, prompts.list().length);
    void controller.sendStatus();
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

  // One notification per burst of requests, cleared once none are left.
  let notified = false;
  function promptsChanged(list: PromptInfo[]): void {
    void setPrompts(list);
    void refresh();
    if (list.length && !notified) {
      notified = true;
      void browser.notifications.create(PROMPT_NOTIFICATION, {
        type: 'basic',
        iconUrl: browser.runtime.getURL('/icon/128.png'),
        title: 'SurfTap: approval needed',
        message: `${list[0]!.caller} wants to use ${list[0]!.tool}. Open SurfTap from the toolbar to decide.`,
      });
    } else if (!list.length && notified) {
      notified = false;
      void browser.notifications.clear(PROMPT_NOTIFICATION);
    }
  }
  const prompts = new Prompts(promptsChanged);
  // Prompts live in this worker; cards a previous worker left are dead.
  void setPrompts([]);
  void browser.notifications.clear(PROMPT_NOTIFICATION);

  const dispatch = browserDispatch({
    prompts,
    started: ({ callId, tool, caller }) => {
      const key = nextRun++;
      running.set(key, { callId, tool, caller });
      void refresh();
      return () => {
        running.delete(key);
        void refresh();
      };
    },
  });

  const controller = new Controller({
    connect: connectWebSocket,
    dispatch,
    status: async () => ({
      type: 'status',
      access: await browserAccess(),
      pendingApprovals: prompts.list().length,
    }),
    // The hub ends those calls itself; this only clears the cards.
    onClosed: () => prompts.cancelAll(new ToolError('expired', 'the hub connection closed')),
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

  browser.runtime.onMessage.addListener((message: PopupMessage, sender, sendResponse) => {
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
        prompts.cancelAll(new AccessDenied('paused', 'the user paused SurfTap in this browser'));
        return pause(message.option).then(refresh);
      case 'resume':
        return resume().then(refresh);
      case 'set-capability':
      case 'limit-capability':
      case 'limit-folder':
      case 'protect-folder':
      case 'set-root-override':
      case 'reset-root-overrides':
      case 'import-settings': {
        // Settings change only from the settings page. Answered through
        // sendResponse: Chrome versions this supports ignore a returned
        // promise.
        if (sender.url !== browser.runtime.getURL('/options.html')) {
          sendResponse(false);
          return;
        }
        const saved =
          message.type === 'set-capability'
            ? setCapability(message.capability, message.setting)
            : message.type === 'limit-capability'
              ? setLimited(message.capability, message.limited)
              : message.type === 'limit-folder'
                ? setLimitFolder(message.capability, message.id, message.on)
                : message.type === 'protect-folder'
                  ? setFolderProtected(message.id, message.protected)
                  : message.type === 'set-root-override'
                    ? setRootOverride(message.id, message.override)
                    : message.type === 'import-settings'
                      ? importPolicy(message.policy, message.basis)
                      : resetRootOverrides();
        saved.then(
          () => {
            sendResponse(true);
            void refresh();
          },
          () => sendResponse(false),
        );
        return true;
      }
      case 'decide':
        prompts.decide(message.requestId, message.decision);
        return;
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
