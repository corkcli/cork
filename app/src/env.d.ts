// The parts of Electron's <webview> the window uses (its full types live
// with Node's, which the window never loads).
import "react";

declare global {
  namespace Electron {
    interface IpcMessageEvent extends Event {
      channel: string;
      args: any[];
    }
    interface WebviewTag extends HTMLElement {
      send(channel: string, ...args: unknown[]): Promise<void>;
      loadURL(url: string): Promise<void>;
      goBack(): void;
      goForward(): void;
      reload(): void;
      getURL(): string;
      addEventListener(type: "ipc-message", listener: (event: IpcMessageEvent) => void): void;
      addEventListener(type: "did-navigate" | "did-navigate-in-page" | "dom-ready", listener: () => void): void;
      removeEventListener(type: "ipc-message", listener: (event: IpcMessageEvent) => void): void;
      removeEventListener(type: "did-navigate" | "did-navigate-in-page" | "dom-ready", listener: () => void): void;
    }
  }
}

declare module "react" {
  namespace JSX {
    interface IntrinsicElements {
      webview: React.DetailedHTMLProps<React.HTMLAttributes<HTMLElement>, HTMLElement> & { src?: string; partition?: string };
    }
  }
}
