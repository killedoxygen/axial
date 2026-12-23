package axial;

import com.google.gson.*;
import java.nio.file.*;
import java.util.*;

/** Writes everything that the compiler makes for one request. */
public final class Emit {
    private record Manifest(int javaTarget, List<Contracts.Capability> capabilities,
                            Map<String, Compiler.Output> emitted) {}

    public static void main(String[] args) throws Exception {
        Path request = Path.of(args[0]).toAbsolutePath(), output = Files.createDirectory(Path.of(args[1]));
        var inputs = new Inputs(request.getParent(), new Gson().fromJson(Files.readString(request), Inputs.Request.class));
        var result = Compiler.run(inputs, Families.ALL);
        for (var entry : result.classes().entrySet()) {
            Path file = output.resolve("classes/" + entry.getKey() + ".class");
            Files.createDirectories(file.getParent());
            Files.write(file, entry.getValue());
        }
        var json = new GsonBuilder().serializeNulls().disableHtmlEscaping().setPrettyPrinting().create();
        Files.writeString(output.resolve("manifest.json"),
            json.toJson(new Manifest(inputs.java, result.capabilities(), result.emitted())) + "\n");
        for (var plan : result.capabilities())
            System.out.println(plan.id() + " " + (plan.refusalReason() == null ? plan.adapter() : plan.refusalReason()));
    }
}
