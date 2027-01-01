# Using Rocker on a CORSAIR XENEON EDGE or a second Windows touchscreen

Want to turn down a chat app, open a pinned app or see what's using RAM without covering your main screen? [Rocker for Windows](../README.md) puts those controls in a window you can move to a second monitor.

The XENEON EDGE is a 2560 × 720 touchscreen. Use **Desktop** mode for Windows apps. If you want a widget inside the iCUE grid, Rocker doesn't provide one. This guide follows Corsair's display instructions. Operation on a physical XENEON EDGE remains unverified.

## Set up the second screen

1. With iCUE open, choose **XENEON EDGE → Screen Setup** and switch **iCUE Widgets** to **Desktop**. If the screen already shows the Windows desktop, skip this step. [Corsair's display mode guide](https://www.corsair.com/uk/en/explorer/diy-builder/accessories/how-to-switch-between-widgets-and-monitor-on-xeneon-edge/) also explains how to switch back.
2. Press **Windows key + P** and choose **Extend**. In **Settings → System → Display**, use **Identify** to check which screen is which. [Microsoft's multiple monitor guide](https://support.microsoft.com/en-gb/windows/hardware/display-graphics/how-to-use-multiple-monitors-in-windows) covers arranging displays.
3. [Install Rocker for Windows x64](../README.md#install). It's free and open source. The installer is unsigned. [Check the download](../README.md#code-signing-policy) before opening it.
4. Open **Rocker** from Start. Drag its window onto the second screen and maximise it. Select **Quick**. You can leave the Windows taskbar and clipboard settings alone.

![Rocker touch layouts showing pinned apps, individual windows, sound and brightness controls, and app memory use](wide.png)

## What can I control by touch?

| Task | Control |
|---|---|
| Launch an app or switch windows | In **Quick**, tap a pinned app or an open app. If it has several windows, pick the one you want. |
| Turn down just one app | Tap the arrow beside **Sound** to open the volume mixer. Adjust the slider for the app playing audio. |
| See what slowed the PC down | In **Running now**, look at CPU and memory history, then select an app to inspect it. |
| Find a large download | In **Storage**, check the biggest files or compare scans to see which folders grew. |

## What if it doesn't work?

- **The two screens show the same thing.** Choose **Extend** instead of **Duplicate** in Windows. Move the window again.
- **Widgets cover the desktop.** Check that the EDGE is in Desktop mode. To return to your widget layout, switch the display mode back in iCUE.
- **Taps go to the wrong screen.** In iCUE, open **Screen Setup → Run Wizard** and follow [Corsair's device setup and calibration instructions](https://www.corsair.com/uk/en/explorer/gamer/monitors/corsair-xeneon-edge/). Check touch in a second Windows app before changing Rocker settings.
- **Brightness doesn't change.** Rocker needs a monitor that accepts brightness commands over its cable. Use the monitor's controls if it doesn't.

[Windows tools and shortcuts](../README.md#windows-tools) · [Privacy and local data](../PRIVACY.md) · [Report a problem](../README.md#report-a-problem)
