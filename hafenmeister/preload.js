'use strict';
const { contextBridge, ipcRenderer, webUtils } = require('electron');

const call = (name) => async (...args) => {
  const r = await ipcRenderer.invoke(name, ...args);
  if (!r.ok) throw new Error(r.error);
  return r.value;
};
const on = (ch) => (fn) => ipcRenderer.on(ch, (_e, d) => fn(d));

contextBridge.exposeInMainWorld('api', {
  platform: process.platform,
  ports: { list: call('ports:list'), end: call('ports:end'), scan: call('ports:scan'), onScan: on('scan') },
  files: {
    list: call('files:list'), places: call('files:places'), mkdir: call('files:mkdir'), rename: call('files:rename'),
    conflicts: call('files:conflicts'), transfer: call('files:transfer'), trash: call('files:trash'), open: call('files:open'),
    reveal: call('files:reveal'), watch: call('files:watch'), onTransfer: on('transfer'), onChanged: on('changed'),
    pathOf: (file) => webUtils.getPathForFile(file),
  },
  cancel: call('job:cancel'),
  copyText: call('clipboard:write'),
  loadState: call('state:load'),
  saveState: call('state:save'),
});
