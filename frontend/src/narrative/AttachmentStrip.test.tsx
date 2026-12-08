import { describe, it, expect, vi, beforeEach } from "vitest";
import { render, screen, waitFor, fireEvent } from "@testing-library/react";
import { AttachmentStrip } from "./AttachmentStrip";

const readImageDataUrl = vi.fn();
vi.mock("../api", () => ({
  readImageDataUrl: (sessionId: string, path: string) => readImageDataUrl(sessionId, path),
}));

const image = {
  path: "attachments/story/a.png",
  media_type: "image/png",
  width: 640,
  height: 480,
};

beforeEach(() => {
  readImageDataUrl.mockReset();
  readImageDataUrl.mockResolvedValue("data:image/png;base64,AAAA");
});

describe("台词附带的图", () => {
  it("没有附件时什么都不画", () => {
    const { container } = render(<AttachmentStrip sessionId="s1" attachments={undefined} />);
    expect(container.querySelector('[data-testid="message-attachments"]')).toBeNull();
  });

  it("按路径懒加载，读回来才画缩略图", async () => {
    render(<AttachmentStrip sessionId="s1" attachments={[image]} />);
    // 先是一块占位（按真实比例），不是空白。
    expect(screen.getByTestId("attachment-loading")).toBeTruthy();
    const img = await screen.findByAltText("台词附带的图片");
    expect(img.getAttribute("src")).toBe("data:image/png;base64,AAAA");
    expect(readImageDataUrl).toHaveBeenCalledWith("s1", "attachments/story/a.png");
  });

  it("读不到时说「这张图打不开」，不画空框", async () => {
    readImageDataUrl.mockRejectedValue("文件不在了");
    render(<AttachmentStrip sessionId="s1" attachments={[image]} />);
    await waitFor(() => expect(screen.getByText("这张图打不开")).toBeTruthy());
  });

  it("点击缩略图打开大图", async () => {
    render(<AttachmentStrip sessionId="s1" attachments={[image]} />);
    const button = await screen.findByRole("button", { name: "查看大图" });
    fireEvent.click(button);
    expect(screen.getByRole("dialog", { name: "图片" })).toBeTruthy();
  });

  it("没有会话时不发起读取", () => {
    render(<AttachmentStrip sessionId={null} attachments={[image]} />);
    expect(readImageDataUrl).not.toHaveBeenCalled();
  });
});
