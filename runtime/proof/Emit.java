package axial;

import com.google.gson.Gson;
import java.nio.file.*;

/** Writes everything that the compiler makes for one request. */
public final class Emit {
    public static void main(String[] args) throws Exception {
        Path request = Path.of(args[0]).toAbsolutePath(), output = Files.createDirectory(Path.of(args[1]));
        var inputs = new Inputs(request.getParent(), new Gson().fromJson(Files.readString(request), Inputs.Request.class));
        var result = Compiler.run(inputs, Families.ALL);
        for (var entry : result.classes().entrySet()) {
            Path file = output.resolve("classes/" + entry.getKey() + ".class");
            Files.createDirectories(file.getParent());
            Files.write(file, entry.getValue());
        }
        Files.writeString(output.resolve("manifest.json"), result.manifest().json(null));
        for (var plan : result.manifest().capabilities())
            System.out.println(plan.id() + " " + (plan.refusalReason() == null ? plan.adapter() : plan.refusalReason()));
    }
}
