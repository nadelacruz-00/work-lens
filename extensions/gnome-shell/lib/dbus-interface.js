// The WorkLens D-Bus interface, embedded so enable() does no file I/O.
// dbus.xml stays canonical; tests/dbus-interface.test.js keeps the two identical.
export const INTERFACE_XML = `<node>
  <interface name="org.gnome.Shell.Extensions.WorkLens">
    <method name="Pair">
      <arg type="s" direction="in" name="token"/>
      <arg type="b" direction="out" name="ok"/>
    </method>
    <method name="GetInfo">
      <arg type="s" direction="out" name="json"/>
    </method>
    <method name="CaptureFocused">
      <arg type="s" direction="in" name="token"/>
      <arg type="b" direction="in" name="include_cursor"/>
      <arg type="u" direction="in" name="scale_percent"/>
      <arg type="u" direction="in" name="jpeg_quality"/>
      <arg type="ay" direction="out" name="jpeg"/>
    </method>
    <method name="CaptureWindow">
      <arg type="s" direction="in" name="token"/>
      <arg type="t" direction="in" name="window_id"/>
      <arg type="b" direction="in" name="include_cursor"/>
      <arg type="u" direction="in" name="scale_percent"/>
      <arg type="u" direction="in" name="jpeg_quality"/>
      <arg type="t" direction="out" name="captured_window_id"/>
      <arg type="ay" direction="out" name="jpeg"/>
    </method>
    <method name="PickWindow">
      <arg type="s" direction="in" name="token"/>
      <arg type="s" direction="out" name="wm_class"/>
    </method>
    <method name="SetStatus">
      <arg type="s" direction="in" name="token"/>
      <arg type="s" direction="in" name="state"/>
      <arg type="s" direction="in" name="label"/>
    </method>
    <method name="GetSettings">
      <arg type="s" direction="in" name="token"/>
      <arg type="s" direction="out" name="json"/>
    </method>
    <method name="SetSettings">
      <arg type="s" direction="in" name="token"/>
      <arg type="s" direction="in" name="json"/>
      <arg type="b" direction="out" name="ok"/>
    </method>
    <signal name="FocusChanged"><arg type="s" name="json"/></signal>
    <signal name="Locked"/>
    <signal name="Unlocked"/>
    <signal name="Idle"/>
    <signal name="Active"/>
    <signal name="MenuAction"><arg type="s" name="action"/></signal>
  </interface>
</node>
`;
