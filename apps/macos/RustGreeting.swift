import VimUniversalCoreFFI

public func rustGreeting() -> String {
    let pointer = vim_universal_hello_world()
    return String(cString: pointer!)
}
